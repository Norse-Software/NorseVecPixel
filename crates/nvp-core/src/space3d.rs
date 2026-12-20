//! 2.5D layers, a camera, lights, depth of field and motion blur.
//!
//! A layer stays a flat picture. Its 3D switch (`LayerSpace::three_d`) puts the plane into a 3D
//! world: the layer's own 2D transform places it in the plane z = 0 as before, then the plane is
//! turned about the layer's anchor (orientation, then X and Y rotation; the Z rotation is the
//! 2D rotation), lifted to its Z position and seen through a camera with a perspective
//! projection. The picture of a plane through a pinhole camera is a homography of the plane, so
//! the renderers only need one 3x3 matrix per layer: no new geometry pipeline.
//!
//! The world uses canvas pixels: x to the right, y down, z away from the viewer. Without a
//! camera layer the default camera sits in front of the canvas centre at its focal distance and
//! looks straight at it, so a 3D layer with Z 0 and no 3D rotation looks exactly as in 2D.
//!
//! A camera or a light is an empty group with a `LayerSpace` that says what it is; its 2D
//! position is its position on the canvas, `z` its depth. They draw nothing.
//!
//! What the renderers draw is worked out by `Document::for_render` (`resolve_space`): every 3D
//! or motion-blurred layer gets a `Shown` (one homography per time sample, the light it
//! receives); 3D layers next to each other are drawn far to near; defocused layers get a blur.
//! Motion blur averages the layer's picture over sub-frame placements (`LayerSpace::subs`,
//! written by `anim::pose`), so it costs extra samples only where something moves.

use crate::document::Document;
use crate::filter::Filter;
use crate::history::Command;
use crate::layer::{LayerId, LayerKind};
use crate::transform::Transform;

/// Most time samples of motion blur.
pub const MAX_BLUR_SAMPLES: usize = 16;
/// Largest depth-of-field blur radius (canvas pixels; the Gaussian Blur limit).
pub const MAX_DOF_RADIUS: f32 = 100.0;
/// Nearest distance in front of the camera that is drawn (canvas pixels).
pub const NEAR: f64 = 1.0;
/// Largest absolute coordinate, focal length or distance kept.
const LIMIT: f32 = 1.0e6;

/// A plane-to-plane perspective map: (x, y) -> (X / W, Y / W) with (X, Y, W) = m * (x, y, 1),
/// rows first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Homography {
    pub m: [f64; 9],
}

impl Homography {
    pub const IDENTITY: Homography = Homography {
        m: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
    };

    pub fn from_affine(t: Transform) -> Homography {
        Homography {
            m: [
                f64::from(t.a),
                f64::from(t.c),
                f64::from(t.tx),
                f64::from(t.b),
                f64::from(t.d),
                f64::from(t.ty),
                0.0,
                0.0,
                1.0,
            ],
        }
    }

    /// The map that applies `self` first and `next` second.
    pub fn then(self, next: Homography) -> Homography {
        let (a, b) = (next.m, self.m);
        let mut m = [0.0; 9];
        for r in 0..3 {
            for c in 0..3 {
                m[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
            }
        }
        Homography { m }
    }

    /// (X, Y, W) of a point.
    pub fn project(self, p: (f64, f64)) -> (f64, f64, f64) {
        let m = self.m;
        (
            m[0] * p.0 + m[1] * p.1 + m[2],
            m[3] * p.0 + m[4] * p.1 + m[5],
            m[6] * p.0 + m[7] * p.1 + m[8],
        )
    }

    /// Where a point lands; `None` when it lies on or behind the horizon (W not positive).
    pub fn apply(self, p: (f64, f64)) -> Option<(f64, f64)> {
        let (x, y, w) = self.project(p);
        (w > 1e-9 && x.is_finite() && y.is_finite()).then(|| (x / w, y / w))
    }

    pub fn inverse(self) -> Option<Homography> {
        let m = self.m;
        let c00 = m[4] * m[8] - m[5] * m[7];
        let c01 = m[5] * m[6] - m[3] * m[8];
        let c02 = m[3] * m[7] - m[4] * m[6];
        let det = m[0] * c00 + m[1] * c01 + m[2] * c02;
        if !det.is_finite() || det.abs() < 1e-18 {
            return None;
        }
        let inv = [
            c00,
            m[2] * m[7] - m[1] * m[8],
            m[1] * m[5] - m[2] * m[4],
            c01,
            m[0] * m[8] - m[2] * m[6],
            m[2] * m[3] - m[0] * m[5],
            c02,
            m[1] * m[6] - m[0] * m[7],
            m[0] * m[4] - m[1] * m[3],
        ];
        // Scaled so that the last entry is about 1: the f32 copies the shaders get stay precise.
        let s = if inv[8].abs() > 1e-12 {
            1.0 / inv[8]
        } else {
            1.0 / det
        };
        Some(Homography {
            m: inv.map(|v| v * s),
        })
    }

    /// The nine numbers as f32 for a shader (rows first).
    pub fn to_f32(self) -> [f32; 9] {
        self.m.map(|v| v as f32)
    }

    /// The bounding box (x0, y0, x1, y1) of rectangle `r` (x0, y0, x1, y1) after the map;
    /// `None` when part of it lies behind the horizon (it may reach any distance).
    pub fn bounds_of(self, r: (f64, f64, f64, f64)) -> Option<(f64, f64, f64, f64)> {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for p in [(r.0, r.1), (r.2, r.1), (r.0, r.3), (r.2, r.3)] {
            let (x, y) = self.apply(p)?;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        Some((x0, y0, x1, y1))
    }

    /// Whether the map is a plain affine map (bottom row 0 0 1).
    pub fn is_affine(self) -> bool {
        self.m[6] == 0.0 && self.m[7] == 0.0 && self.m[8] == 1.0
    }
}

/// Kinds of light.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LightKind {
    /// Light from everywhere: every lit layer gets it whatever way it faces.
    Ambient,
    /// Light from one direction (from the light's position towards its target).
    Parallel,
    /// Light from one point in every direction.
    #[default]
    Point,
    /// A point light that shines in a cone towards its target.
    Spot,
}

impl LightKind {
    pub const ALL: [LightKind; 4] = [
        LightKind::Ambient,
        LightKind::Parallel,
        LightKind::Point,
        LightKind::Spot,
    ];

    pub fn code(self) -> &'static str {
        match self {
            LightKind::Ambient => "ambient",
            LightKind::Parallel => "parallel",
            LightKind::Point => "point",
            LightKind::Spot => "spot",
        }
    }

    pub fn from_code(s: &str) -> Option<LightKind> {
        LightKind::ALL.into_iter().find(|k| k.code() == s.trim())
    }

    pub fn label(self) -> &'static str {
        match self {
            LightKind::Ambient => "Ambient",
            LightKind::Parallel => "Parallel",
            LightKind::Point => "Point",
            LightKind::Spot => "Spot",
        }
    }
}

/// What makes an empty group a camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Focal length in canvas pixels (the distance at which one canvas pixel is one pixel).
    pub zoom: f32,
    /// Point of interest the camera looks at; `None` = a one-node camera turned by its
    /// orientation and rotations.
    pub target: Option<[f32; 3]>,
    /// Depth of field.
    pub dof: bool,
    /// Distance from the camera that is sharp.
    pub focus: f32,
    /// Blur radius (canvas pixels) of a layer twice as far as the focus distance.
    pub aperture: f32,
}

impl Camera {
    /// The camera a canvas of `w` x `h` gets: a normal lens, looking at the canvas centre.
    pub fn for_canvas(w: u32, h: u32) -> Camera {
        let zoom = default_zoom(w);
        Camera {
            zoom,
            target: Some([w as f32 / 2.0, h as f32 / 2.0, 0.0]),
            dof: false,
            focus: zoom,
            aperture: 20.0,
        }
    }

    pub fn cleaned(self) -> Camera {
        Camera {
            zoom: fin(self.zoom, 1000.0).clamp(1.0, LIMIT),
            target: self.target.map(|t| t.map(|v| fin(v, 0.0))),
            dof: self.dof,
            focus: fin(self.focus, 1000.0).clamp(1.0, LIMIT),
            aperture: fin(self.aperture, 0.0).clamp(0.0, 1000.0),
        }
    }
}

/// The focal length of a normal lens for a canvas `w` pixels wide.
pub fn default_zoom(w: u32) -> f32 {
    (w.max(1) as f32 * 50.0 / 36.0).max(1.0)
}

/// What makes an empty group a light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub kind: LightKind,
    /// Linear-light colour multiplier, 0..=1 each.
    pub colour: [f32; 3],
    /// 1 = 100 %.
    pub intensity: f32,
    /// Where a parallel or spot light points (world point).
    pub target: [f32; 3],
    /// Full cone angle of a spot light (degrees).
    pub cone: f32,
    /// Share of the cone that fades out (0..=1).
    pub feather: f32,
}

impl Light {
    pub fn new(kind: LightKind, target: [f32; 3]) -> Light {
        Light {
            kind,
            colour: [1.0; 3],
            intensity: if kind == LightKind::Ambient { 0.2 } else { 1.0 },
            target,
            cone: 90.0,
            feather: 0.5,
        }
    }

    pub fn cleaned(self) -> Light {
        Light {
            kind: self.kind,
            colour: self.colour.map(|c| fin(c, 1.0).clamp(0.0, 1.0)),
            intensity: fin(self.intensity, 1.0).clamp(0.0, 10.0),
            target: self.target.map(|v| fin(v, 0.0)),
            cone: fin(self.cone, 90.0).clamp(1.0, 179.0),
            feather: fin(self.feather, 0.5).clamp(0.0, 1.0),
        }
    }
}

/// The numbers that place a node at one time (for motion blur's sub-frames).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose3 {
    pub transform: Transform,
    pub z: f32,
    pub x_rotation: f32,
    pub y_rotation: f32,
    pub orientation: [f32; 3],
    pub anchor_z: f32,
    pub zoom: f32,
    pub target: [f32; 3],
}

/// What the renderers draw for a 3D or motion-blurred layer (derived; made by
/// `Document::for_render` in its copy, never saved).
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// Maps from the layer's displayed picture to the canvas, one per time sample (at most
    /// `MAX_BLUR_SAMPLES`); the picture shown is their average.
    pub maps: Vec<Homography>,
    /// Light the layer receives (linear-light multiplier of its colour; 1 = unlit).
    pub shade: [f32; 3],
    /// Distance in front of the camera (3D layers; for sorting and depth of field).
    pub depth: f64,
}

/// A layer's place in space: the 3D switch and settings, the motion-blur switch, and whether
/// it is a camera or a light.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerSpace {
    pub three_d: bool,
    pub motion_blur: bool,
    /// Distance from the canvas plane (positive = away from the viewer).
    pub z: f32,
    pub x_rotation: f32,
    pub y_rotation: f32,
    /// Degrees about x, y and z, applied before the rotations.
    pub orientation: [f32; 3],
    /// How far the plane sits in front of (negative) or behind its anchor.
    pub anchor_z: f32,
    /// Takes light from the scene's lights (3D layers).
    pub lit: bool,
    pub camera: Option<Camera>,
    pub light: Option<Light>,
    /// Sub-frame placements for motion blur, written by `anim::pose` (derived, never saved).
    pub subs: Vec<Pose3>,
    /// Render instruction, only in `Document::for_render`'s copy (derived, never saved).
    pub shown: Option<Shown>,
}

impl Default for LayerSpace {
    fn default() -> Self {
        LayerSpace {
            three_d: false,
            motion_blur: false,
            z: 0.0,
            x_rotation: 0.0,
            y_rotation: 0.0,
            orientation: [0.0; 3],
            anchor_z: 0.0,
            lit: true,
            camera: None,
            light: None,
            subs: Vec::new(),
            shown: None,
        }
    }
}

fn fin(v: f32, or: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-LIMIT, LIMIT)
    } else {
        or
    }
}

impl LayerSpace {
    /// The settings made safe (finite, in range); derived parts dropped.
    pub fn cleaned(&self) -> LayerSpace {
        LayerSpace {
            three_d: self.three_d,
            motion_blur: self.motion_blur,
            z: fin(self.z, 0.0),
            x_rotation: fin(self.x_rotation, 0.0),
            y_rotation: fin(self.y_rotation, 0.0),
            orientation: self.orientation.map(|v| fin(v, 0.0)),
            anchor_z: fin(self.anchor_z, 0.0),
            lit: self.lit,
            camera: self.camera.map(Camera::cleaned),
            light: self.light.map(Light::cleaned),
            subs: Vec::new(),
            shown: None,
        }
    }

    /// Whether nothing is switched on (the layer is plain 2D).
    pub fn is_plain(&self) -> bool {
        !self.three_d && !self.motion_blur && self.camera.is_none() && self.light.is_none()
    }

    /// A camera or a light: draws nothing.
    pub fn is_node(&self) -> bool {
        self.camera.is_some() || self.light.is_some()
    }

    /// The numbers of the node now, with transform `t`.
    pub fn pose(&self, t: Transform) -> Pose3 {
        Pose3 {
            transform: t,
            z: self.z,
            x_rotation: self.x_rotation,
            y_rotation: self.y_rotation,
            orientation: self.orientation,
            anchor_z: self.anchor_z,
            zoom: self.camera.map_or(1000.0, |c| c.zoom),
            target: self
                .camera
                .and_then(|c| c.target)
                .unwrap_or(self.light.map_or([0.0; 3], |l| l.target)),
        }
    }
}

/// The comp's motion blur.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionBlur {
    /// The comp switch: layers with their own switch on are blurred only while it is on.
    pub on: bool,
    /// How long the shutter is open, in degrees of a frame (360 = the whole frame).
    pub angle: f32,
    /// When it opens, in degrees of a frame relative to the frame's time.
    pub phase: f32,
    /// Most time samples per frame (the renderers use fewer where things move little).
    pub samples: u32,
}

impl Default for MotionBlur {
    fn default() -> Self {
        MotionBlur {
            on: false,
            angle: 180.0,
            phase: -90.0,
            samples: 16,
        }
    }
}

impl MotionBlur {
    pub fn cleaned(self) -> MotionBlur {
        MotionBlur {
            on: self.on,
            angle: if self.angle.is_finite() {
                self.angle.clamp(0.0, 720.0)
            } else {
                180.0
            },
            phase: if self.phase.is_finite() {
                self.phase.clamp(-360.0, 360.0)
            } else {
                -90.0
            },
            samples: self.samples.clamp(2, MAX_BLUR_SAMPLES as u32),
        }
    }

    /// Offsets in seconds-of-a-frame (multiply by the frame length) of every sample.
    pub fn offsets(self) -> impl Iterator<Item = f64> {
        let s = self.cleaned();
        let n = s.samples as usize;
        (0..n).map(move |k| {
            (f64::from(s.phase) + f64::from(s.angle) * (k as f64 + 0.5) / n as f64) / 360.0
        })
    }
}

/// Animatable fields of a layer's space (`anim::Prop::Space(field)`).
pub mod field {
    pub const Z: u8 = 0;
    pub const X_ROTATION: u8 = 1;
    pub const Y_ROTATION: u8 = 2;
    pub const ORIENTATION: u8 = 3;
    pub const ANCHOR_Z: u8 = 4;
    pub const ZOOM: u8 = 5;
    pub const TARGET: u8 = 6;
    pub const FOCUS: u8 = 7;
    pub const APERTURE: u8 = 8;
    pub const INTENSITY: u8 = 9;
    pub const COLOUR: u8 = 10;
    pub const CONE: u8 = 11;
    pub const FEATHER: u8 = 12;
    pub const COUNT: u8 = 13;
    /// Text ids, in field order.
    pub const IDS: [&str; COUNT as usize] = [
        "3d/z",
        "3d/x_rotation",
        "3d/y_rotation",
        "3d/orientation",
        "3d/anchor_z",
        "camera/zoom",
        "camera/target",
        "camera/focus",
        "camera/aperture",
        "light/intensity",
        "light/colour",
        "light/cone",
        "light/feather",
    ];
    pub const LABELS: [&str; COUNT as usize] = [
        "Z Position",
        "X Rotation",
        "Y Rotation",
        "Orientation",
        "Anchor Z",
        "Zoom",
        "Point of Interest",
        "Focus Distance",
        "Aperture",
        "Intensity",
        "Light Colour",
        "Cone Angle",
        "Cone Feather",
    ];

    /// Numbers in the value.
    pub fn dims(f: u8) -> usize {
        match f {
            ORIENTATION | TARGET | COLOUR => 3,
            _ => 1,
        }
    }
}

impl LayerSpace {
    /// Whether field `f` exists on this layer.
    pub fn has(&self, f: u8) -> bool {
        use field::*;
        match f {
            Z | ORIENTATION => self.three_d || self.is_node(),
            X_ROTATION | Y_ROTATION | ANCHOR_Z => self.three_d || self.camera.is_some(),
            ZOOM | FOCUS | APERTURE => self.camera.is_some(),
            TARGET => {
                self.camera.is_some_and(|c| c.target.is_some())
                    || self.light.is_some_and(|l| l.kind != LightKind::Ambient)
            }
            INTENSITY | COLOUR => self.light.is_some(),
            CONE | FEATHER => self.light.is_some_and(|l| l.kind == LightKind::Spot),
            _ => false,
        }
    }

    pub fn get(&self, f: u8) -> Option<[f64; 4]> {
        use field::*;
        if !self.has(f) {
            return None;
        }
        let one = |v: f32| Some([f64::from(v), 0.0, 0.0, 0.0]);
        let three = |v: [f32; 3]| Some([f64::from(v[0]), f64::from(v[1]), f64::from(v[2]), 0.0]);
        match f {
            Z => one(self.z),
            X_ROTATION => one(self.x_rotation),
            Y_ROTATION => one(self.y_rotation),
            ORIENTATION => three(self.orientation),
            ANCHOR_Z => one(self.anchor_z),
            ZOOM => one(self.camera?.zoom),
            TARGET => match (self.camera, self.light) {
                (Some(c), _) => three(c.target?),
                (None, Some(l)) => three(l.target),
                _ => None,
            },
            FOCUS => one(self.camera?.focus),
            APERTURE => one(self.camera?.aperture),
            INTENSITY => one(self.light?.intensity),
            COLOUR => three(self.light?.colour),
            CONE => one(self.light?.cone),
            FEATHER => one(self.light?.feather),
            _ => None,
        }
    }

    /// Sets field `f` (made safe); true when it changed.
    pub fn set(&mut self, f: u8, v: [f64; 4]) -> bool {
        use field::*;
        if !self.has(f) {
            return false;
        }
        let before = self.clone();
        let x = |i: usize| v[i] as f32;
        let x3 = [x(0), x(1), x(2)];
        match f {
            Z => self.z = x(0),
            X_ROTATION => self.x_rotation = x(0),
            Y_ROTATION => self.y_rotation = x(0),
            ORIENTATION => self.orientation = x3,
            ANCHOR_Z => self.anchor_z = x(0),
            ZOOM => {
                if let Some(c) = self.camera.as_mut() {
                    c.zoom = x(0);
                }
            }
            TARGET => {
                if let Some(c) = self.camera.as_mut() {
                    c.target = Some(x3);
                } else if let Some(l) = self.light.as_mut() {
                    l.target = x3;
                }
            }
            FOCUS => {
                if let Some(c) = self.camera.as_mut() {
                    c.focus = x(0);
                }
            }
            APERTURE => {
                if let Some(c) = self.camera.as_mut() {
                    c.aperture = x(0);
                }
            }
            INTENSITY | COLOUR | CONE | FEATHER => {
                if let Some(l) = self.light.as_mut() {
                    match f {
                        INTENSITY => l.intensity = x(0),
                        COLOUR => l.colour = x3,
                        CONE => l.cone = x(0),
                        _ => l.feather = x(0),
                    }
                }
            }
            _ => return false,
        }
        let subs = std::mem::take(&mut self.subs);
        let shown = self.shown.take();
        *self = self.cleaned();
        self.subs = subs;
        self.shown = shown;
        *self != before
    }

    /// Writes field `f` of a sub-frame placement.
    pub fn set_in_pose(p: &mut Pose3, f: u8, v: [f64; 4]) {
        use field::*;
        let x = |i: usize| fin(v[i] as f32, 0.0);
        match f {
            Z => p.z = x(0),
            X_ROTATION => p.x_rotation = x(0),
            Y_ROTATION => p.y_rotation = x(0),
            ORIENTATION => p.orientation = [x(0), x(1), x(2)],
            ANCHOR_Z => p.anchor_z = x(0),
            ZOOM => p.zoom = x(0).max(1.0),
            TARGET => p.target = [x(0), x(1), x(2)],
            _ => {}
        }
    }
}

// --- vectors and turns ---------------------------------------------------------------------

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm(a: V3) -> Option<V3> {
    let l = dot(a, a).sqrt();
    (l > 1e-12 && l.is_finite()).then(|| [a[0] / l, a[1] / l, a[2] / l])
}

/// A 3x3 rotation, rows first.
type M3 = [f64; 9];

fn mul(a: M3, b: M3) -> M3 {
    let mut m = [0.0; 9];
    for r in 0..3 {
        for c in 0..3 {
            m[r * 3 + c] = (0..3).map(|k| a[r * 3 + k] * b[k * 3 + c]).sum();
        }
    }
    m
}

fn apply3(m: M3, v: V3) -> V3 {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
        m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
    ]
}

fn rot_x(deg: f32) -> M3 {
    let (s, c) = f64::from(deg).to_radians().sin_cos();
    [1.0, 0.0, 0.0, 0.0, c, -s, 0.0, s, c]
}

fn rot_y(deg: f32) -> M3 {
    let (s, c) = f64::from(deg).to_radians().sin_cos();
    [c, 0.0, s, 0.0, 1.0, 0.0, -s, 0.0, c]
}

fn rot_z(deg: f32) -> M3 {
    let (s, c) = f64::from(deg).to_radians().sin_cos();
    [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0]
}

/// Orientation, then X and Y rotation.
fn turn_of(p: &Pose3) -> M3 {
    let o = p.orientation;
    mul(
        mul(mul(rot_x(o[0]), rot_y(o[1])), rot_z(o[2])),
        mul(rot_x(p.x_rotation), rot_y(p.y_rotation)),
    )
}

/// A camera at one time: position, its right / down / forward axes and focal length.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub eye: V3,
    pub right: V3,
    pub down: V3,
    pub forward: V3,
    pub zoom: f64,
    /// Centre of the canvas (the principal point).
    pub centre: (f64, f64),
}

impl View {
    /// The default camera of a canvas: in front of its centre, looking straight at it.
    pub fn default_for(w: u32, h: u32) -> View {
        let zoom = f64::from(default_zoom(w));
        let centre = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        View {
            eye: [centre.0, centre.1, -zoom],
            right: [1.0, 0.0, 0.0],
            down: [0.0, 1.0, 0.0],
            forward: [0.0, 0.0, 1.0],
            zoom,
            centre,
        }
    }

    /// A camera node placed by `p` at canvas position `at`.
    fn of(p: &Pose3, at: (f64, f64), has_target: bool, w: u32, h: u32) -> View {
        let eye = [at.0, at.1, f64::from(p.z)];
        let centre = (f64::from(w) / 2.0, f64::from(h) / 2.0);
        let zoom = f64::from(p.zoom.max(1.0));
        let roll = p.transform.rotation_degrees();
        let (mut right, mut down, mut forward) =
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        if has_target {
            let t = p.target.map(f64::from);
            if let Some(f) = norm(sub(t, eye)) {
                forward = f;
                right = norm(cross([0.0, 1.0, 0.0], f)).unwrap_or([1.0, 0.0, 0.0]);
                down = cross(f, right);
            }
            let r = mul(turn_of(p), rot_z(roll));
            // The camera's own turns act in its frame (roll about its forward axis).
            let basis = |v: V3| {
                let l = apply3(r, v);
                [
                    right[0] * l[0] + down[0] * l[1] + forward[0] * l[2],
                    right[1] * l[0] + down[1] * l[1] + forward[1] * l[2],
                    right[2] * l[0] + down[2] * l[1] + forward[2] * l[2],
                ]
            };
            let (r0, d0, f0) = (
                basis([1.0, 0.0, 0.0]),
                basis([0.0, 1.0, 0.0]),
                basis([0.0, 0.0, 1.0]),
            );
            right = r0;
            down = d0;
            forward = f0;
        } else {
            let r = mul(turn_of(p), rot_z(roll));
            right = apply3(r, right);
            down = apply3(r, down);
            forward = apply3(r, forward);
        }
        View {
            eye,
            right,
            down,
            forward,
            zoom,
            centre,
        }
    }

    /// Camera coordinates of a world point: (across, down, distance in front).
    pub fn to_camera(&self, p: V3) -> V3 {
        let d = sub(p, self.eye);
        [dot(self.right, d), dot(self.down, d), dot(self.forward, d)]
    }

    /// The homography taking a world plane `origin + u * ex + v * ey` to the canvas.
    fn plane(&self, origin: V3, ex: V3, ey: V3) -> Homography {
        let (o, a, b) = (
            self.to_camera(origin),
            [
                dot(self.right, ex),
                dot(self.down, ex),
                dot(self.forward, ex),
            ],
            [
                dot(self.right, ey),
                dot(self.down, ey),
                dot(self.forward, ey),
            ],
        );
        let (f, (cx, cy)) = (self.zoom, self.centre);
        Homography {
            m: [
                f * a[0] + cx * a[2],
                f * b[0] + cx * b[2],
                f * o[0] + cx * o[2],
                f * a[1] + cy * a[2],
                f * b[1] + cy * b[2],
                f * o[1] + cy * o[2],
                a[2],
                b[2],
                o[2],
            ],
        }
    }
}

/// The world plane of a 3D layer at one time: the point its layer-grid origin lands on and the
/// world vectors of one layer pixel across and down. `pivot` is the anchor on the parent plane.
fn layer_plane(p: &Pose3, pivot: (f64, f64)) -> [V3; 3] {
    let t = p.transform;
    let r = turn_of(p);
    let ex = apply3(r, [f64::from(t.a), f64::from(t.b), 0.0]);
    let ey = apply3(r, [f64::from(t.c), f64::from(t.d), 0.0]);
    let o = apply3(
        r,
        [
            f64::from(t.tx) - pivot.0,
            f64::from(t.ty) - pivot.1,
            -f64::from(p.anchor_z),
        ],
    );
    [
        [pivot.0 + o[0], pivot.1 + o[1], f64::from(p.z) + o[2]],
        ex,
        ey,
    ]
}

/// The canvas map of a 3D layer's grid at one time through `view` (before the parents' 2D
/// transform); `None` when the plane is edge-on or behind the camera.
pub fn plane_map(p: &Pose3, pivot: (f64, f64), view: &View) -> Option<Homography> {
    let [o, ex, ey] = layer_plane(p, pivot);
    let h = view.plane(o, ex, ey);
    h.m.iter().all(|v| v.is_finite()).then_some(h)
}

/// The light a 3D layer at world point `at` with unit normal `normal` receives.
pub fn shade_at(lights: &[(Light, V3)], at: V3, normal: V3, eye: V3) -> [f32; 3] {
    // Two-sided: the side that faces the camera is lit.
    let n = if dot(normal, sub(eye, at)) < 0.0 {
        normal.map(|v| -v)
    } else {
        normal
    };
    let mut out = [0.0f64; 3];
    for (l, pos) in lights {
        let k = match l.kind {
            LightKind::Ambient => 1.0,
            LightKind::Parallel => {
                norm(sub(*pos, l.target.map(f64::from))).map_or(0.0, |d| dot(n, d).max(0.0))
            }
            LightKind::Point | LightKind::Spot => {
                let Some(d) = norm(sub(*pos, at)) else {
                    continue;
                };
                let mut k = dot(n, d).max(0.0);
                if l.kind == LightKind::Spot {
                    let axis = norm(sub(l.target.map(f64::from), *pos)).unwrap_or([0.0, 0.0, 1.0]);
                    let angle = dot(axis, d.map(|v| -v))
                        .clamp(-1.0, 1.0)
                        .acos()
                        .to_degrees();
                    let half = f64::from(l.cone) / 2.0;
                    let inner = half * (1.0 - f64::from(l.feather));
                    k *= if angle <= inner {
                        1.0
                    } else if angle >= half {
                        0.0
                    } else {
                        let s = (half - angle) / (half - inner).max(1e-9);
                        s * s * (3.0 - 2.0 * s)
                    };
                }
                k
            }
        };
        for c in 0..3 {
            out[c] += f64::from(l.colour[c]) * f64::from(l.intensity) * k;
        }
    }
    out.map(|v| v.clamp(0.0, 16.0) as f32)
}

/// Depth-of-field blur radius of a layer `depth` in front of camera `c`.
pub fn dof_radius(c: &Camera, depth: f64) -> f32 {
    if !c.dof || depth <= NEAR {
        return 0.0;
    }
    let r = f64::from(c.aperture) * (depth - f64::from(c.focus)).abs() / depth;
    (r as f32).clamp(0.0, MAX_DOF_RADIUS)
}

/// Picks `n` of `count` samples, spread evenly.
pub fn pick_samples(count: usize, n: usize) -> impl Iterator<Item = usize> {
    let n = n.clamp(1, count.max(1));
    (0..n).map(move |k| {
        if n == 1 {
            count / 2
        } else {
            ((k as f64 + 0.5) * count as f64 / n as f64 - 0.5).round() as usize
        }
        .min(count.saturating_sub(1))
    })
}

/// How many samples a layer needs when its corners move `travel` canvas pixels over the
/// shutter: one per two pixels, at least two once it moves half a pixel, at most `max`.
pub fn samples_for(travel: f64, max: usize) -> usize {
    if !(travel.is_finite() && travel >= 0.5) {
        return 1;
    }
    ((travel / 2.0).ceil() as usize + 1).clamp(2, max.max(2))
}

impl Document {
    /// The transform applied to a layer's displayed picture before its own transform (a sharp
    /// picture's scale, a warp's frame offset).
    pub fn display_pre(&self, id: LayerId) -> Transform {
        if let Some((k, _)) = self.sharp_picture(id) {
            return Transform::scale_about(1.0 / k, 1.0 / k, (0.0, 0.0));
        }
        match self.warp(id).and_then(|w| w.frame()) {
            Some([x, y, _, _]) => Transform::translate(x as f32, y as f32),
            None => Transform::IDENTITY,
        }
    }

    /// The space settings of a layer (none for a plain 2D layer).
    pub fn space(&self, id: LayerId) -> Option<&LayerSpace> {
        self.layer(id)?.space.as_deref()
    }

    /// Whether any layer is 3D, motion-blurred, a camera or a light.
    pub fn has_space(&self) -> bool {
        self.layer_slots()
            .iter()
            .flatten()
            .any(|l| l.space.as_ref().is_some_and(|s| !s.is_plain()))
    }

    /// The render instruction of a layer in `for_render`'s copy.
    pub fn shown_space(&self, id: LayerId) -> Option<&Shown> {
        self.layer(id)?.space.as_ref()?.shown.as_ref()
    }

    /// The camera that sees the scene now: the topmost visible camera layer.
    pub fn active_camera(&self) -> Option<LayerId> {
        let mut found = None;
        for id in self.draw_order() {
            if let Some(l) = self.layer(id)
                && l.visible
                && l.space.as_ref().is_some_and(|s| s.camera.is_some())
            {
                found = Some(id);
            }
        }
        found
    }

    /// Every layer, bottom first, depth first.
    fn draw_order(&self) -> Vec<LayerId> {
        let mut out = Vec::new();
        let mut stack: Vec<(Vec<LayerId>, usize)> = vec![(self.roots().to_vec(), 0)];
        while let Some((list, i)) = stack.pop() {
            if i >= list.len() {
                continue;
            }
            let id = list[i];
            let kids = self
                .layer(id)
                .map(|l| l.children.clone())
                .unwrap_or_default();
            stack.push((list, i + 1));
            out.push(id);
            if !kids.is_empty() && out.len() < 1_000_000 {
                stack.push((kids, 0));
            }
        }
        out
    }

    /// The pivot (anchor on the parent plane) of 3D layer `id` placed by `t`.
    fn pivot_of(&self, id: LayerId, t: Transform) -> (f64, f64) {
        let anchor = self
            .anim()
            .xf_base(id)
            .map(|b| b.anchor)
            .unwrap_or_else(|| crate::anim::xform::default_anchor(self, id));
        let o = crate::anim::xform::content_origin(self, id);
        let (x, y) = t.apply(((anchor[0] - o[0]) as f32, (anchor[1] - o[1]) as f32));
        (f64::from(x), f64::from(y))
    }

    /// The camera view at sample `k` of `n` (the default camera when there is none).
    fn view_at(&self, cam: Option<LayerId>, k: Option<usize>) -> View {
        let (w, h) = self.canvas_size();
        let Some(cid) = cam else {
            return View::default_for(w, h);
        };
        let Some(l) = self.layer(cid) else {
            return View::default_for(w, h);
        };
        let Some(s) = l.space.as_deref() else {
            return View::default_for(w, h);
        };
        let main = s.pose(l.transform);
        let p = k.and_then(|k| s.subs.get(k)).copied().unwrap_or(main);
        let parent = l
            .parent
            .map_or(Transform::IDENTITY, |pid| self.effective_transform(pid));
        let (x, y) = p.transform.then(parent).apply((0.0, 0.0));
        let has_target = s.camera.is_some_and(|c| c.target.is_some());
        View::of(&p, (f64::from(x), f64::from(y)), has_target, w, h)
    }

    /// Works out what the renderers draw for 3D layers, motion blur, cameras and lights (see
    /// the module comment). Called on `for_render`'s copy.
    pub(crate) fn resolve_space(&mut self) {
        let blur = self.anim().setup.motion_blur.cleaned();

        let cam = self.active_camera();
        let camera = cam.and_then(|c| self.space(c)).and_then(|s| s.camera);
        let cam_subs = cam.and_then(|c| self.space(c)).map_or(0, |s| s.subs.len());
        let main_view = self.view_at(cam, None);
        // Lights: (light, world position).
        let mut lights: Vec<(Light, V3)> = Vec::new();
        let mut nodes: Vec<LayerId> = Vec::new();
        let ids: Vec<LayerId> = self.layer_slots().iter().flatten().map(|l| l.id).collect();
        for &id in &ids {
            let Some(l) = self.layer(id) else { continue };
            let Some(s) = l.space.as_deref() else {
                continue;
            };
            if s.is_node() {
                nodes.push(id);
                if let Some(li) = s.light
                    && l.visible
                {
                    let (x, y) = self.effective_transform(id).apply((0.0, 0.0));
                    lights.push((li, [f64::from(x), f64::from(y), f64::from(s.z)]));
                }
            }
        }
        let mut dof: Vec<(LayerId, f32)> = Vec::new();
        for &id in &ids {
            let Some(l) = self.layer(id) else { continue };
            let Some(s) = l.space.as_deref() else {
                continue;
            };
            if s.is_node() || !matches!(l.kind, LayerKind::Pixel) || !l.visible {
                continue;
            }
            let blurred = blur.on && s.motion_blur && !s.subs.is_empty();
            if !s.three_d && !blurred {
                continue;
            }
            let pre = Homography::from_affine(self.display_pre(id));
            let parent = Homography::from_affine(
                l.parent
                    .map_or(Transform::IDENTITY, |p| self.effective_transform(p)),
            );
            let main = s.pose(l.transform);
            let three_d = s.three_d;
            let map_of = |p: &Pose3, view: &View| -> Option<Homography> {
                let h = if three_d {
                    plane_map(p, self.pivot_of(id, p.transform), view)?
                } else {
                    Homography::from_affine(p.transform)
                };
                Some(pre.then(h).then(parent))
            };
            // Every sample's map: sub-frames when blurred (the camera's own sub-frames with
            // them when it has as many), else the frame itself.
            let mut maps: Vec<Option<Homography>> = Vec::new();
            if blurred {
                for (k, p) in s.subs.iter().enumerate().take(MAX_BLUR_SAMPLES) {
                    let view = if cam_subs == s.subs.len() {
                        self.view_at(cam, Some(k))
                    } else {
                        main_view
                    };
                    maps.push(map_of(p, &view));
                }
            }
            let main_map = map_of(&main, &main_view);
            // A plane behind the camera is not drawn.
            let Some(main_map) = main_map else {
                if let Some(l) = self.layers[id.0 as usize].as_mut() {
                    l.visible = false;
                }
                continue;
            };
            let maps: Vec<Homography> = maps.into_iter().flatten().collect();
            let content = self
                .display_image_size(id)
                .map(|(w, h)| (0.0, 0.0, f64::from(w), f64::from(h)));
            // A picture wholly behind the camera is not drawn (a part behind it is cut away
            // per pixel by the renderers).
            if three_d
                && let Some(r) = content
                && [(r.0, r.1), (r.2, r.1), (r.0, r.3), (r.2, r.3)]
                    .iter()
                    .all(|&c| main_map.apply(c).is_none())
            {
                if let Some(l) = self.layers[id.0 as usize].as_mut() {
                    l.visible = false;
                }
                continue;
            }
            // Adaptive count: by how far the corners travel over the shutter, along their path
            // (a layer that shakes back and forth within a frame, such as a wiggle, travels
            // further than from its first place to its last).
            let chosen: Vec<Homography> = if maps.len() >= 2 {
                let travel = content.map_or(f64::INFINITY, |r| {
                    let corners = [(r.0, r.1), (r.2, r.1), (r.0, r.3), (r.2, r.3)];
                    let mut most = 0.0f64;
                    for c in corners {
                        let mut path = 0.0f64;
                        for w in maps.windows(2) {
                            match (w[0].apply(c), w[1].apply(c)) {
                                (Some(p), Some(q)) => path += (p.0 - q.0).hypot(p.1 - q.1),
                                _ => path = f64::INFINITY,
                            }
                        }
                        most = most.max(path);
                    }
                    most
                });
                let n = samples_for(travel, blur.samples as usize);
                if n <= 1 {
                    vec![main_map]
                } else {
                    pick_samples(maps.len(), n).map(|i| maps[i]).collect()
                }
            } else {
                vec![main_map]
            };
            if !three_d && chosen.len() <= 1 {
                continue;
            }
            // Light and depth from the plane's anchor.
            let (shade, depth) = if three_d {
                let pivot = self.pivot_of(id, main.transform);
                let world = [pivot.0, pivot.1, f64::from(main.z)];
                let depth = main_view.to_camera(world)[2];
                let shade = if s.lit && !lights.is_empty() {
                    let normal = apply3(turn_of(&main), [0.0, 0.0, -1.0]);
                    shade_at(&lights, world, normal, main_view.eye)
                } else {
                    [1.0; 3]
                };
                (shade, depth)
            } else {
                ([1.0; 3], 0.0)
            };
            if three_d && let Some(c) = camera {
                let r = dof_radius(&c, depth);
                if r >= 0.5 {
                    dof.push((id, r));
                }
            }
            if let Some(sp) = self.layers[id.0 as usize]
                .as_mut()
                .and_then(|l| l.space.as_mut())
            {
                sp.shown = Some(Shown {
                    maps: chosen,
                    shade,
                    depth,
                });
            }
        }
        // Cameras and lights draw nothing.
        for id in nodes {
            if let Some(l) = self.layers[id.0 as usize].as_mut() {
                l.visible = false;
            }
        }
        self.sort_by_depth();
        for (id, r) in dof {
            self.wrap_with_blur(id, r);
        }
    }

    /// Size of a pixel layer's displayed picture.
    fn display_image_size(&self, id: LayerId) -> Option<(u32, u32)> {
        if let Some((_, p)) = self.sharp_picture(id) {
            return Some((p.width(), p.height()));
        }
        if let Some([_, _, w, h]) = self.warp(id).and_then(|w| w.frame()) {
            return Some((w.max(0) as u32, h.max(0) as u32));
        }
        self.pixels(id).map(|p| (p.width(), p.height()))
    }

    /// In every list, runs of 3D layers next to each other are put far first (painter's order,
    /// by the distance of each plane's anchor; planes that cut through each other are drawn
    /// whole, one over the other).
    fn sort_by_depth(&mut self) {
        let mut lists: Vec<Option<LayerId>> = vec![None];
        lists.extend(
            self.layer_slots()
                .iter()
                .flatten()
                .filter(|l| l.kind == LayerKind::Group)
                .map(|l| Some(l.id)),
        );
        for parent in lists {
            let list: Vec<LayerId> = match parent {
                None => self.roots().to_vec(),
                Some(p) => self
                    .layer(p)
                    .map(|l| l.children.clone())
                    .unwrap_or_default(),
            };
            let depth = |d: &Document, id: LayerId| {
                d.space(id)
                    .filter(|s| s.three_d)
                    .and_then(|s| s.shown.as_ref())
                    .map(|s| s.depth)
            };
            let mut sorted = list.clone();
            let mut i = 0;
            while i < sorted.len() {
                if depth(self, sorted[i]).is_none() {
                    i += 1;
                    continue;
                }
                let mut j = i;
                while j < sorted.len() && depth(self, sorted[j]).is_some() {
                    j += 1;
                }
                // Bottom of the list is drawn first: the farthest goes there.
                sorted[i..j].sort_by(|&a, &b| {
                    let (da, db) = (depth(self, a).unwrap_or(0.0), depth(self, b).unwrap_or(0.0));
                    db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
                });
                i = j;
            }
            if sorted != list {
                *self.siblings_mut(parent) = sorted;
            }
        }
    }

    /// Puts layer `id` in a group of its own with a Gaussian Blur of `radius` on top (depth of
    /// field). The group takes the layer's place, blend mode, opacity and visibility.
    fn wrap_with_blur(&mut self, id: LayerId, radius: f32) {
        let Some(layer) = self.layer(id).cloned() else {
            return;
        };
        let parent = layer.parent;
        let Ok(group) = self.add_layer(parent, layer.name.clone(), LayerKind::Group) else {
            return;
        };
        let siblings = self.siblings_mut(parent);
        siblings.pop();
        if let Some(at) = siblings.iter().position(|&c| c == id) {
            siblings[at] = group;
        }
        if let Some(g) = self.layers[group.0 as usize].as_mut() {
            g.visible = layer.visible;
            g.opacity = layer.opacity;
            g.blend = layer.blend;
            g.clipped = layer.clipped;
            g.blend_if = layer.blend_if;
            g.children = vec![id];
        }
        if let Some(l) = self.layers[id.0 as usize].as_mut() {
            l.parent = Some(group);
            l.opacity = 1.0;
            l.blend = crate::BlendMode::Normal;
            l.clipped = false;
            l.blend_if = None;
        }
        self.render_wrap.entry(id).or_insert(group);
        let _ = self.add_filter_layer(
            Some(group),
            "depth of field",
            Filter::GaussianBlur { radius },
        );
    }

    /// Sets (or clears, with `None` or a plain value) a layer's space settings; true when it
    /// changed. Derived parts are kept.
    pub fn set_space(&mut self, id: LayerId, space: Option<LayerSpace>) -> bool {
        let Some(old) = self.layer(id).map(|l| l.space.clone()) else {
            return false;
        };
        let new = space.map(|s| s.cleaned()).filter(|s| !s.is_plain());
        let same = match (&old, &new) {
            (None, None) => true,
            (Some(a), Some(b)) => a.cleaned() == *b,
            _ => false,
        };
        if same {
            return false;
        }
        if let Some(l) = self.layer_mut(id) {
            l.space = new.map(Box::new);
        }
        true
    }
}

/// Undoable: changes a layer's space settings (3D switch and values, motion-blur switch,
/// camera, light).
#[derive(Debug)]
pub struct SetSpace {
    id: LayerId,
    other: Option<LayerSpace>,
}

impl SetSpace {
    pub fn new(id: LayerId, space: Option<LayerSpace>) -> Self {
        Self { id, other: space }
    }
}

impl Command for SetSpace {
    fn label(&self) -> &str {
        "Change 3D settings"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), crate::document::DocError> {
        let old = doc
            .layer(self.id)
            .ok_or(crate::document::DocError::NoSuchLayer(self.id))?
            .space
            .as_deref()
            .cloned();
        doc.set_space(self.id, self.other.take());
        self.other = old;
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), crate::document::DocError> {
        self.apply(doc)
    }
}

#[cfg(test)]
#[path = "space3d_tests.rs"]
mod tests;
