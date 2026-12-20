//! Perspective and mesh warps of a pixel layer.
//!
//! A warp is kept next to the layer's own pixels (`Layer::warp`) and never changes them: the
//! picture that is shown is worked out from the pixels and the warp (`nvp_raster::shown_pixels`)
//! and cached in the document. Applying the warp (`BakeWarp`) replaces the pixels by that picture.
//!
//! Coordinates are in the layer's own pixel grid, like the layer's pixels; the layer transform
//! is applied after the warp.

use crate::document::{DocError, Document};
use crate::history::Command;
use crate::layer::{LayerId, LayerKind};
use crate::pixels::TiledImage;
use crate::transform::Transform;
use std::hash::{Hash, Hasher};

/// Mesh sizes (points per side) the warp accepts.
pub const MIN_MESH: u32 = 2;
pub const MAX_MESH: u32 = 8;
/// Largest side of the warped picture, in pixels.
pub const MAX_WARP_SIDE: i32 = 12_000;
/// Warped coordinates are kept within this range.
const LIMIT: f32 = 100_000.0;

#[derive(Clone, Debug, PartialEq)]
pub enum WarpKind {
    /// Where the corners of the source rectangle go: top-left, top-right, bottom-right,
    /// bottom-left. The quadrilateral must be convex.
    Perspective { corners: [[f32; 2]; 4] },
    /// A grid of `cols` x `rows` points, row-major, where the points of the regular grid over
    /// the source rectangle go. Between the points the surface is a smooth (Catmull-Rom) one.
    Mesh {
        cols: u32,
        rows: u32,
        points: Vec<[f32; 2]>,
    },
    /// A triangle mesh: where the points `rest` (the layer's own pixel grid) go (`posed`), the
    /// picture inside each triangle following affinely. Written by a puppet (`rig.rs`), never
    /// edited directly; drawn in list order, a later triangle covering an earlier one.
    Triangles {
        rest: std::sync::Arc<Vec<[f32; 2]>>,
        posed: Vec<[f32; 2]>,
        tris: std::sync::Arc<Vec<[u32; 3]>>,
    },
}

/// Most points and triangles of a triangle warp.
pub const MAX_TRIANGLE_POINTS: usize = 60_000;
pub const MAX_TRIANGLES: usize = 60_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Warp {
    /// The part of the layer's pixels that is warped: x, y, width, height.
    pub src: [i32; 4],
    pub kind: WarpKind,
}

impl Warp {
    /// A perspective warp that does nothing yet, over `src` (x, y, width, height).
    pub fn perspective(src: [i32; 4]) -> Self {
        let [x, y, w, h] = src.map(|v| v as f32);
        Self {
            src,
            kind: WarpKind::Perspective {
                corners: [[x, y], [x + w, y], [x + w, y + h], [x, y + h]],
            },
        }
    }

    /// A mesh warp that does nothing yet.
    pub fn mesh(src: [i32; 4], cols: u32, rows: u32) -> Self {
        let (cols, rows) = (
            cols.clamp(MIN_MESH, MAX_MESH),
            rows.clamp(MIN_MESH, MAX_MESH),
        );
        let [x, y, w, h] = src.map(|v| v as f32);
        let mut points = Vec::new();
        for j in 0..rows {
            for i in 0..cols {
                points.push([
                    x + w * i as f32 / (cols - 1) as f32,
                    y + h * j as f32 / (rows - 1) as f32,
                ]);
            }
        }
        Self {
            src,
            kind: WarpKind::Mesh { cols, rows, points },
        }
    }

    /// The same warp as a mesh of another size: the new points are put on the present surface.
    pub fn resized_mesh(&self, cols: u32, rows: u32) -> Self {
        let WarpKind::Mesh {
            cols: c,
            rows: r,
            points,
        } = &self.kind
        else {
            return Self::mesh(self.src, cols, rows);
        };
        let (cols, rows) = (
            cols.clamp(MIN_MESH, MAX_MESH),
            rows.clamp(MIN_MESH, MAX_MESH),
        );
        let mut out = Vec::new();
        for j in 0..rows {
            for i in 0..cols {
                let u = (c - 1) as f32 * i as f32 / (cols - 1) as f32;
                let v = (r - 1) as f32 * j as f32 / (rows - 1) as f32;
                out.push(mesh_eval(points, *c, *r, u, v));
            }
        }
        Self {
            src: self.src,
            kind: WarpKind::Mesh {
                cols,
                rows,
                points: out,
            },
        }
    }

    /// Whether the warp is a triangle mesh written by a puppet.
    pub fn is_triangles(&self) -> bool {
        matches!(self.kind, WarpKind::Triangles { .. })
    }

    /// Whether the warp leaves the picture as it is.
    pub fn is_identity(&self) -> bool {
        let same = match &self.kind {
            WarpKind::Perspective { .. } => Self::perspective(self.src),
            WarpKind::Mesh { cols, rows, .. } => Self::mesh(self.src, *cols, *rows),
            WarpKind::Triangles { rest, posed, .. } => return rest.as_slice() == posed.as_slice(),
        };
        same.kind == self.kind
    }

    /// Repairs a warp from a file or a drag: finite numbers within range, a valid mesh size,
    /// a sensible source rectangle. `false` when it cannot be used at all.
    pub fn sanitize(&mut self) -> bool {
        let [x, y, w, h] = self.src;
        if w < 1 || h < 1 || w > MAX_WARP_SIDE || h > MAX_WARP_SIDE {
            return false;
        }
        if x.abs() > 1_000_000 || y.abs() > 1_000_000 {
            return false;
        }
        let fix = |p: &mut [f32; 2]| {
            for v in p.iter_mut() {
                if !v.is_finite() {
                    *v = 0.0;
                }
                *v = v.clamp(-LIMIT, LIMIT);
            }
        };
        match &mut self.kind {
            WarpKind::Perspective { corners } => corners.iter_mut().for_each(fix),
            WarpKind::Mesh { cols, rows, points } => {
                if !(MIN_MESH..=MAX_MESH).contains(cols)
                    || !(MIN_MESH..=MAX_MESH).contains(rows)
                    || points.len() != (*cols * *rows) as usize
                {
                    return false;
                }
                points.iter_mut().for_each(fix);
            }
            WarpKind::Triangles { rest, posed, tris } => {
                if rest.len() > MAX_TRIANGLE_POINTS
                    || tris.len() > MAX_TRIANGLES
                    || posed.len() != rest.len()
                    || rest
                        .iter()
                        .flatten()
                        .any(|v| !v.is_finite() || v.abs() > LIMIT)
                    || tris.iter().flatten().any(|&i| i as usize >= rest.len())
                {
                    return false;
                }
                posed.iter_mut().for_each(fix);
            }
        }
        self.is_valid()
    }

    /// A perspective warp needs a convex quadrilateral of some size; a mesh is always fine.
    pub fn is_valid(&self) -> bool {
        match &self.kind {
            WarpKind::Mesh { .. } | WarpKind::Triangles { .. } => true,
            WarpKind::Perspective { corners } => {
                let mut sign = 0.0f32;
                for i in 0..4 {
                    let (a, b, c) = (corners[i], corners[(i + 1) % 4], corners[(i + 2) % 4]);
                    let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
                    if cross.abs() < 1e-3 {
                        return false;
                    }
                    if sign == 0.0 {
                        sign = cross.signum();
                    } else if cross.signum() != sign {
                        return false;
                    }
                }
                true
            }
        }
    }

    /// The control points as they are moved on the canvas (the corners, or the mesh points).
    pub fn handles(&self) -> Vec<[f32; 2]> {
        match &self.kind {
            WarpKind::Perspective { corners } => corners.to_vec(),
            WarpKind::Mesh { points, .. } => points.clone(),
            // A puppet's mesh is moved by its pins, not point by point.
            WarpKind::Triangles { .. } => Vec::new(),
        }
    }

    /// Moves control point `i` to `to`.
    pub fn set_handle(&mut self, i: usize, to: [f32; 2]) {
        let slot = match &mut self.kind {
            WarpKind::Perspective { corners } => corners.get_mut(i),
            WarpKind::Mesh { points, .. } => points.get_mut(i),
            WarpKind::Triangles { .. } => None,
        };
        if let Some(s) = slot {
            *s = to;
        }
    }

    /// The area of the layer's grid the warped picture covers: x, y, width, height, cut to a
    /// window around the source so that a wild warp cannot ask for an enormous picture.
    pub fn frame(&self) -> Option<[i32; 4]> {
        let pts: Vec<[f32; 2]> = match &self.kind {
            WarpKind::Perspective { corners } => corners.to_vec(),
            WarpKind::Mesh { cols, rows, points } => {
                let mut v = Vec::new();
                let (nu, nv) = ((cols - 1) * 16, (rows - 1) * 16);
                for j in 0..=nv {
                    for i in 0..=nu {
                        v.push(mesh_eval(
                            points,
                            *cols,
                            *rows,
                            i as f32 / 16.0,
                            j as f32 / 16.0,
                        ));
                    }
                }
                v
            }
            WarpKind::Triangles { posed, .. } => posed.clone(),
        };
        let [sx, sy, sw, sh] = self.src;
        let pad = (sw.max(sh)).saturating_mul(2);
        let (wx0, wy0) = (sx.saturating_sub(pad), sy.saturating_sub(pad));
        let (wx1, wy1) = (
            sx.saturating_add(sw).saturating_add(pad),
            sy.saturating_add(sh).saturating_add(pad),
        );
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in pts {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return None;
        }
        let x0 = (x0.floor() as i32).saturating_sub(1).max(wx0);
        let y0 = (y0.floor() as i32).saturating_sub(1).max(wy0);
        let x1 = (x1.ceil() as i32).saturating_add(1).min(wx1);
        let y1 = (y1.ceil() as i32).saturating_add(1).min(wy1);
        let (w, h) = (
            x1.saturating_sub(x0).min(MAX_WARP_SIDE),
            y1.saturating_sub(y0).min(MAX_WARP_SIDE),
        );
        (w >= 1 && h >= 1).then_some([x0, y0, w, h])
    }

    /// A number that changes whenever the warp does (for caches).
    pub fn fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.src.hash(&mut h);
        match &self.kind {
            WarpKind::Perspective { corners } => {
                0u8.hash(&mut h);
                for p in corners {
                    p[0].to_bits().hash(&mut h);
                    p[1].to_bits().hash(&mut h);
                }
            }
            WarpKind::Mesh { cols, rows, points } => {
                1u8.hash(&mut h);
                cols.hash(&mut h);
                rows.hash(&mut h);
                for p in points {
                    p[0].to_bits().hash(&mut h);
                    p[1].to_bits().hash(&mut h);
                }
            }
            WarpKind::Triangles { rest, posed, tris } => {
                2u8.hash(&mut h);
                for p in rest.iter().chain(posed) {
                    p[0].to_bits().hash(&mut h);
                    p[1].to_bits().hash(&mut h);
                }
                tris.hash(&mut h);
            }
        }
        h.finish()
    }
}

fn catmull_rom(p: [f32; 4], t: f32) -> f32 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * p[1]
        + (-p[0] + p[2]) * t
        + (2.0 * p[0] - 5.0 * p[1] + 4.0 * p[2] - p[3]) * t2
        + (-p[0] + 3.0 * p[1] - 3.0 * p[2] + p[3]) * t3)
}

/// The point of a mesh surface at grid position (`u`, `v`), `u` in `0..=cols-1`, `v` in
/// `0..=rows-1`. The surface passes through every control point.
pub fn mesh_eval(points: &[[f32; 2]], cols: u32, rows: u32, u: f32, v: f32) -> [f32; 2] {
    let (cols, rows) = (cols as i32, rows as i32);
    let u = u.clamp(0.0, (cols - 1) as f32);
    let v = v.clamp(0.0, (rows - 1) as f32);
    let (i, j) = (
        (u.floor() as i32).min(cols - 2),
        (v.floor() as i32).min(rows - 2),
    );
    let (tu, tv) = (u - i as f32, v - j as f32);
    // Beyond the grid the surface goes on in a straight line, so a flat grid stays flat.
    let at = |ci: i32, cj: i32| {
        let get = |a: i32, b: i32| points[(b * cols + a) as usize];
        let along = |a: i32, b: i32, n: i32, horizontal: bool| -> [f32; 2] {
            // Position `a` along an axis of `n` points, other index `b`.
            let pt = |k: i32| if horizontal { get(k, b) } else { get(b, k) };
            if a < 0 {
                let (p0, p1) = (pt(0), pt(1));
                [2.0 * p0[0] - p1[0], 2.0 * p0[1] - p1[1]]
            } else if a > n - 1 {
                let (p0, p1) = (pt(n - 1), pt(n - 2));
                [2.0 * p0[0] - p1[0], 2.0 * p0[1] - p1[1]]
            } else {
                pt(a)
            }
        };
        if cj < 0 || cj > rows - 1 {
            // Extend the (clamped-in-x) rows vertically.
            let first = |r: i32| along(ci, r, cols, true);
            let (p0, p1) = if cj < 0 {
                (first(0), first(1))
            } else {
                (first(rows - 1), first(rows - 2))
            };
            [2.0 * p0[0] - p1[0], 2.0 * p0[1] - p1[1]]
        } else {
            along(ci, cj, cols, true)
        }
    };
    let mut out = [0.0f32; 2];
    for (c, o) in out.iter_mut().enumerate() {
        let mut column = [0.0f32; 4];
        for (k, slot) in column.iter_mut().enumerate() {
            let cj = j - 1 + k as i32;
            *slot = catmull_rom(
                [
                    at(i - 1, cj)[c],
                    at(i, cj)[c],
                    at(i + 1, cj)[c],
                    at(i + 2, cj)[c],
                ],
                tu,
            );
        }
        *o = catmull_rom(column, tv);
    }
    out
}

/// The projective map that takes the four points `from` to the four points `to`, as a row-major
/// 3x3 matrix; `None` when the points are degenerate.
pub fn quad_homography(from: [[f64; 2]; 4], to: [[f64; 2]; 4]) -> Option<[f64; 9]> {
    // Eight equations, eight unknowns (h22 = 1).
    let mut m = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let ([x, y], [u, v]) = (from[i], to[i]);
        m[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        m[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    for col in 0..8 {
        let pivot = (col..8).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
        if m[pivot][col].abs() < 1e-12 {
            return None;
        }
        m.swap(col, pivot);
        let d = m[col][col];
        m[col].iter_mut().for_each(|v| *v /= d);
        for r in 0..8 {
            if r != col {
                let f = m[r][col];
                if f != 0.0 {
                    let row = m[col];
                    for (k, v) in m[r].iter_mut().enumerate() {
                        *v -= f * row[k];
                    }
                }
            }
        }
    }
    Some([
        m[0][8], m[1][8], m[2][8], m[3][8], m[4][8], m[5][8], m[6][8], m[7][8], 1.0,
    ])
}

/// The inverse of a row-major 3x3 matrix.
pub fn invert3(m: [f64; 9]) -> Option<[f64; 9]> {
    let det = m[0] * (m[4] * m[8] - m[5] * m[7]) - m[1] * (m[3] * m[8] - m[5] * m[6])
        + m[2] * (m[3] * m[7] - m[4] * m[6]);
    if det.abs() < 1e-18 {
        return None;
    }
    let d = 1.0 / det;
    Some([
        (m[4] * m[8] - m[5] * m[7]) * d,
        (m[2] * m[7] - m[1] * m[8]) * d,
        (m[1] * m[5] - m[2] * m[4]) * d,
        (m[5] * m[6] - m[3] * m[8]) * d,
        (m[0] * m[8] - m[2] * m[6]) * d,
        (m[2] * m[3] - m[0] * m[5]) * d,
        (m[3] * m[7] - m[4] * m[6]) * d,
        (m[1] * m[6] - m[0] * m[7]) * d,
        (m[0] * m[4] - m[1] * m[3]) * d,
    ])
}

/// What a warped layer shows: the picture and where its top-left pixel sits in the layer's grid.
#[derive(Debug)]
pub struct Shown {
    pub offset: (i32, i32),
    pub image: TiledImage,
}

/// Sets, replaces or removes (`None`) the warp of a layer. One undo step.
pub struct SetWarp {
    layer: LayerId,
    new: Option<Warp>,
    old: Option<Option<Warp>>,
}

impl SetWarp {
    pub fn new(layer: LayerId, new: Option<Warp>) -> Self {
        Self {
            layer,
            new,
            old: None,
        }
    }
}

impl Command for SetWarp {
    fn label(&self) -> &str {
        "Warp layer"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let old = doc.set_warp(self.layer, self.new.clone())?;
        self.old = Some(old);
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        if let Some(old) = self.old.take() {
            doc.set_warp(self.layer, old)?;
        }
        Ok(())
    }
}

/// Makes the warp permanent: the layer's pixels become the warped picture (`image`, whose
/// top-left pixel sits at `offset` in the layer's grid) and the warp is dropped.
pub struct BakeWarp {
    layer: LayerId,
    new: Option<(TiledImage, (i32, i32))>,
    saved: Option<(TiledImage, Warp, Transform)>,
    /// The picture already contains the layer's mask (it was warped with the picture), so the
    /// mask is taken off the layer; kept here for undo.
    fold_mask: bool,
    saved_mask: Option<crate::LayerMask>,
}

impl BakeWarp {
    pub fn new(layer: LayerId, image: TiledImage, offset: (i32, i32)) -> Self {
        Self {
            layer,
            new: Some((image, offset)),
            saved: None,
            fold_mask: false,
            saved_mask: None,
        }
    }

    /// `image` was rendered with the layer's mask folded in (`nvp_raster::render_warp_masked`):
    /// the mask is removed with the bake and comes back on undo.
    pub fn with_mask_folded(mut self) -> Self {
        self.fold_mask = true;
        self
    }
}

impl Command for BakeWarp {
    fn label(&self) -> &str {
        "Apply warp"
    }

    fn apply(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let layer = doc
            .layer(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        if layer.kind != LayerKind::Pixel || layer.warp.is_none() {
            return Err(DocError::Invalid("the layer has no warp".into()));
        }
        let (image, (ox, oy)) = self
            .new
            .take()
            .ok_or_else(|| DocError::Invalid("warp already applied".into()))?;
        let old_transform = layer.transform;
        let warp = doc.set_warp(self.layer, None)?.expect("checked above");
        let slot = doc
            .pixels_mut(self.layer)
            .ok_or(DocError::NoSuchLayer(self.layer))?;
        let old_pixels = std::mem::replace(slot, image);
        if let Some(l) = doc.layer_mut(self.layer) {
            l.transform = Transform::translate(ox as f32, oy as f32).then(old_transform);
        }
        self.saved = Some((old_pixels, warp, old_transform));
        if self.fold_mask {
            self.saved_mask = doc.set_mask(self.layer, None)?;
        }
        Ok(())
    }

    fn revert(&mut self, doc: &mut Document) -> Result<(), DocError> {
        let (pixels, warp, transform) = self.saved.take().expect("revert without apply");
        if self.fold_mask {
            doc.set_mask(self.layer, self.saved_mask.take())?;
        }
        let Some(slot) = doc.pixels_mut(self.layer) else {
            return Ok(());
        };
        let baked = std::mem::replace(slot, pixels);
        if let Some(l) = doc.layer_mut(self.layer) {
            l.transform = transform;
        }
        doc.set_warp(self.layer, Some(warp.clone()))?;
        let offset = warp.frame().map_or((0, 0), |f| (f[0], f[1]));
        self.new = Some((baked, offset));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_warp_changes_nothing_and_a_moved_point_does() {
        let mut w = Warp::mesh([0, 0, 100, 50], 3, 3);
        assert!(w.is_identity());
        w.set_handle(4, [60.0, 20.0]);
        assert!(!w.is_identity());
        assert!(Warp::perspective([0, 0, 10, 10]).is_identity());
    }

    #[test]
    fn the_mesh_surface_passes_through_its_points_and_keeps_a_flat_grid_flat() {
        let w = Warp::mesh([10, 20, 90, 60], 4, 3);
        let WarpKind::Mesh { points, cols, rows } = &w.kind else {
            unreachable!()
        };
        for j in 0..*rows {
            for i in 0..*cols {
                let p = mesh_eval(points, *cols, *rows, i as f32, j as f32);
                assert_eq!(p, points[(j * cols + i) as usize]);
            }
        }
        let mid = mesh_eval(points, *cols, *rows, 1.5, 0.5);
        assert!((mid[0] - (10.0 + 90.0 * 1.5 / 3.0)).abs() < 1e-3);
        assert!((mid[1] - (20.0 + 60.0 * 0.5 / 2.0)).abs() < 1e-3);
    }

    #[test]
    fn resizing_a_mesh_keeps_its_shape() {
        let mut w = Warp::mesh([0, 0, 100, 100], 3, 3);
        w.set_handle(4, [70.0, 40.0]);
        let bigger = w.resized_mesh(5, 5);
        let WarpKind::Mesh { points, .. } = &bigger.kind else {
            unreachable!()
        };
        // The middle point of the 5 x 5 mesh is the old middle point.
        assert_eq!(points[12], [70.0, 40.0]);
    }

    #[test]
    fn perspective_needs_a_convex_quad() {
        let mut w = Warp::perspective([0, 0, 100, 100]);
        assert!(w.is_valid());
        w.set_handle(2, [10.0, 10.0]);
        assert!(!w.is_valid(), "a dented quad is refused");
        let mut bad = Warp::mesh([0, 0, 10, 10], 3, 3);
        if let WarpKind::Mesh { points, .. } = &mut bad.kind {
            points.pop();
        }
        assert!(!bad.sanitize());
        let mut nan = Warp::perspective([0, 0, 10, 10]);
        nan.set_handle(1, [f32::NAN, 0.0]);
        assert!(!nan.sanitize(), "a NaN becomes 0 and the quad collapses");
    }

    #[test]
    fn the_homography_maps_the_corners() {
        let from = [[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [0.0, 50.0]];
        let to = [[10.0, 5.0], [90.0, 0.0], [100.0, 60.0], [0.0, 55.0]];
        let h = quad_homography(from, to).unwrap();
        for i in 0..4 {
            let (x, y) = (from[i][0], from[i][1]);
            let d = h[6] * x + h[7] * y + h[8];
            let (u, v) = (
                (h[0] * x + h[1] * y + h[2]) / d,
                (h[3] * x + h[4] * y + h[5]) / d,
            );
            assert!((u - to[i][0]).abs() < 1e-6 && (v - to[i][1]).abs() < 1e-6);
        }
        let inv = invert3(h).unwrap();
        let (x, y) = (to[2][0], to[2][1]);
        let d = inv[6] * x + inv[7] * y + inv[8];
        assert!(((inv[0] * x + inv[1] * y + inv[2]) / d - 100.0).abs() < 1e-6);
    }

    #[test]
    fn the_frame_covers_the_warped_shape() {
        let mut w = Warp::perspective([0, 0, 100, 100]);
        w.set_handle(1, [140.0, 10.0]);
        let [x, y, fw, fh] = w.frame().unwrap();
        assert!(x <= 0 && y <= 0 && x + fw >= 140 && y + fh >= 100);
    }
}

/// The warped pictures a document has worked out, so that the compositors do not repeat the
/// work. Cloning a document starts with an empty cache; the render copy of `for_render` shares
/// the original's (`share`), since its layers hold the same pixels under the same ids.
#[derive(Default)]
pub struct ShownCache(std::sync::Arc<std::sync::Mutex<ShownMap>>);

/// Per layer: the key the picture was made for, and the picture.
type ShownMap = std::collections::HashMap<LayerId, (u64, std::sync::Arc<Shown>)>;

impl Clone for ShownCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl ShownCache {
    /// The same cache, not a fresh one (entries are keyed by the warp and the source tiles, so
    /// they stay right for a copy whose layers hold the same pixels).
    pub(crate) fn share(&self) -> Self {
        Self(self.0.clone())
    }
}

impl std::fmt::Debug for ShownCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ShownCache")
    }
}

impl ShownCache {
    pub fn get(&self, id: LayerId, key: u64) -> Option<std::sync::Arc<Shown>> {
        let map = self.0.lock().ok()?;
        map.get(&id)
            .filter(|(k, _)| *k == key)
            .map(|(_, s)| s.clone())
    }

    pub fn put(&self, id: LayerId, key: u64, shown: std::sync::Arc<Shown>) {
        if let Ok(mut map) = self.0.lock() {
            map.insert(id, (key, shown));
        }
    }

    pub fn retain(&self, keep: impl Fn(LayerId) -> bool) {
        if let Ok(mut map) = self.0.lock() {
            map.retain(|id, _| keep(*id));
        }
    }
}
