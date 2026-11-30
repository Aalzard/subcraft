//! Stamp kernel: candidate triangles → tiles → UV rasterization → per-texel coverage.
//!
//! For a batch of stamps, each stamp's candidate triangles of the active texture set are found
//! with a BVH volume query and binned by the texture tiles their UV footprint touches. Tiles are
//! then processed in parallel: each candidate triangle is UV-rasterized (≈1 texel rim, so seams
//! get no gaps), the texel's 3D position and geometric normal are reconstructed, and every stamp
//! relevant to the tile evaluates its footprint there. Overlapping triangles of one stamp combine
//! by max; stamps accumulate into the stroke coverage as `cov += a·(1 − cov)` with `a` = footprint
//! × flow, so coverage never exceeds 1 and the stroke opacity caps the final result.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::{Vec2, Vec3};
use subcraft_core::IRect;
use subcraft_image::{TILE_SIZE, TILE_TEXELS};
use subcraft_materials::TextureSetGeometry;
use subcraft_mesh::uv_raster::{bary_point, raster_triangle, triangle_rect};
use subcraft_mesh::{Bvh, Mesh};

use crate::camera::Camera;
use crate::depth::DepthMap;
use crate::settings::Alignment;
use crate::stamp::Stamp;

/// Rim (texels) rasterized around each triangle.
pub const KERNEL_EXPAND: f32 = 1.0;

pub struct KernelInput<'a> {
    pub mesh: &'a Mesh,
    pub bvh: &'a Bvh,
    pub geometry: &'a TextureSetGeometry,
    pub alignment: Alignment,
    pub cameras: &'a [Camera],
    /// Depth map per camera (unused for UV alignment).
    pub depth: &'a [Arc<DepthMap>],
    /// Minimum `n · -projection_dir` for a texel to be painted; `None` disables culling.
    pub backface_cos: Option<f32>,
    /// Brush alpha (tip image); `None` = round procedural tip.
    pub alpha: Option<&'a subcraft_image::Bitmap>,
    /// Screen-space stencil, evaluated in the main (first) camera's viewport.
    pub stencil: Option<&'a crate::stencil::Stencil>,
    /// 2D-view strokes: where texture UV lands in the 2D view, so the stencil masks the texels
    /// under it there (a UV stroke has no camera to project through).
    pub stencil_uv: Option<UvView>,
    /// How the stamps of the stroke combine into its coverage.
    pub stamp_blend: crate::settings::StampBlend,
}

/// Placement of the texture in a 2D view: UV (0..1) maps to `origin + uv * side` pixels of a
/// view `viewport` pixels large, then turns by `rotation` radians (clockwise on screen) about
/// the centre of that square. A stencil laid over that view masks UV strokes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UvView {
    pub origin: Vec2,
    pub side: f32,
    pub viewport: [u32; 2],
    pub rotation: f32,
}

impl UvView {
    /// View pixel of texture position `uv`.
    pub fn to_view(&self, uv: Vec2) -> Vec2 {
        self.turn(self.origin + uv * self.side, self.rotation)
    }
    /// `px` turned by `angle` about the centre of the texture square.
    fn turn(&self, px: Vec2, angle: f32) -> Vec2 {
        if angle == 0.0 {
            return px;
        }
        let center = self.origin + Vec2::splat(self.side * 0.5);
        let (s, c) = angle.sin_cos();
        let d = px - center;
        center + Vec2::new(d.x * c - d.y * s, d.x * s + d.y * c)
    }
    /// Texture position under view pixel `px`.
    pub fn to_uv(&self, px: Vec2) -> Vec2 {
        (self.turn(px, -self.rotation) - self.origin) / self.side.max(1e-6)
    }
}

/// A rasterized texel of one triangle.
#[derive(Clone, Copy, Debug)]
pub struct TexelSample {
    /// Texel index within its tile.
    pub idx: u16,
    pub p: Vec3,
    pub ng: Vec3,
    pub uv: Vec2,
    /// Triangle the texel belongs to (for its UV tangent frame).
    pub tri: u32,
}

/// Work for one tile: triangles to rasterize and stamps to evaluate.
#[derive(Default, Debug)]
pub struct TileWork {
    pub tris: BTreeSet<u32>,
    pub stamps: BTreeSet<u32>,
}

impl KernelInput<'_> {
    fn in_set(&self, t: u32) -> bool {
        self.mesh.tri_material[t as usize] == self.geometry.material_slot
    }

    /// Triangles of the active texture set the stamp can touch.
    pub fn candidates(&self, s: &Stamp) -> Vec<u32> {
        let reach = crate::stamp::reach(self.alpha.is_some());
        let mut out = match self.alignment {
            Alignment::TangentWrap => self.bvh.query_sphere(s.center, s.radius * reach),
            Alignment::TangentPlanar => self.bvh.query_sphere(s.center, s.radius * reach * std::f32::consts::SQRT_2),
            Alignment::Camera => {
                let cam = &self.cameras[s.camera];
                let r_px = s.radius_px * reach;
                let (lo, hi) = (s.screen - Vec2::splat(r_px), s.screen + Vec2::splat(r_px));
                let overlaps = |pts: &mut dyn Iterator<Item = Vec3>| {
                    let (mut min, mut max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
                    for p in pts {
                        let Some(q) = cam.project(p) else { return true };
                        min = min.min(q.truncate());
                        max = max.max(q.truncate());
                    }
                    min.x <= hi.x && max.x >= lo.x && min.y <= hi.y && max.y >= lo.y
                };
                let mut v = Vec::new();
                self.bvh.query(
                    |b| {
                        let c = [b.min, b.max];
                        overlaps(&mut (0..8).map(|i| Vec3::new(c[i & 1].x, c[(i >> 1) & 1].y, c[(i >> 2) & 1].z)))
                    },
                    |t| {
                        if overlaps(&mut self.mesh.tri_positions(t as usize).into_iter()) {
                            v.push(t);
                        }
                    },
                );
                v
            }
            Alignment::Uv => {
                let res = self.geometry.resolution as f32;
                let r = s.radius_uv * reach * res + KERNEL_EXPAND + 1.0;
                let c = s.uv * res;
                let rect = IRect::new((c.x - r).floor() as i32, (c.y - r).floor() as i32, (c.x + r).ceil() as i32, (c.y + r).ceil() as i32);
                let mut set = BTreeSet::new();
                for tile in self.tiles_in(rect) {
                    set.extend(self.geometry.tile_triangles(tile).iter().copied());
                }
                set.into_iter().collect()
            }
        };
        out.retain(|&t| self.in_set(t));
        out
    }

    fn tiles_in(&self, r: IRect) -> Vec<usize> {
        let res = self.geometry.resolution as i32;
        let r = r.intersect(&IRect::new(0, 0, res, res));
        if r.is_empty() {
            return Vec::new();
        }
        let ts = TILE_SIZE as i32;
        let tx = self.geometry.tiles_x as usize;
        let mut out = Vec::new();
        for ty in r.y0 / ts..=(r.y1 - 1) / ts {
            for x in r.x0 / ts..=(r.x1 - 1) / ts {
                out.push(ty as usize * tx + x as usize);
            }
        }
        out
    }

    /// Tiles touched by a triangle's rim-expanded UV footprint.
    pub fn triangle_tiles(&self, t: u32) -> Vec<usize> {
        let res = self.geometry.resolution;
        self.tiles_in(triangle_rect(self.mesh.tri_uvs(t as usize), res, res, KERNEL_EXPAND))
    }

    /// Conservative UV bound of a stamp on one triangle. Tangent footprints fit inside the
    /// candidate sphere; affine world→UV gradients bound its image without sampling a tile.
    /// Add the raster rim because rim samples use barycentrics clamped onto the triangle.
    fn stamp_tiles(&self, t: u32, s: &Stamp) -> Vec<usize> {
        let res = self.geometry.resolution as f32;
        let reach = crate::stamp::reach(self.alpha.is_some());
        let (center, radius) = match self.alignment {
            Alignment::Camera => return self.triangle_tiles(t),
            Alignment::Uv => (s.uv, Vec2::splat(s.radius_uv * reach)),
            Alignment::TangentWrap | Alignment::TangentPlanar => {
                let p = self.mesh.tri_positions(t as usize);
                let (uv, _) = subcraft_mesh::uv_raster::wrap_to_tile(self.mesh.tri_uvs(t as usize));
                let e1 = p[1] - p[0];
                let e2 = p[2] - p[0];
                let n = e1.cross(e2);
                let n2 = n.length_squared();
                if n2 <= 1e-20 { return self.triangle_tiles(t); }
                let d1 = e2.cross(n) / n2;
                let d2 = n.cross(e1) / n2;
                let u = d1 * (uv[1].x - uv[0].x) + d2 * (uv[2].x - uv[0].x);
                let v = d1 * (uv[1].y - uv[0].y) + d2 * (uv[2].y - uv[0].y);
                let delta = s.center - p[0];
                let r = s.radius * reach * if self.alignment == Alignment::TangentPlanar { std::f32::consts::SQRT_2 } else { 1.0 };
                (uv[0] + Vec2::new(u.dot(delta), v.dot(delta)), Vec2::new(u.length(), v.length()) * r)
            }
        };
        let lo = (center - radius) * res - Vec2::splat(KERNEL_EXPAND + 1.0);
        let hi = (center + radius) * res + Vec2::splat(KERNEL_EXPAND + 1.0);
        let rect = IRect::new(lo.x.floor() as i32, lo.y.floor() as i32, hi.x.ceil() as i32, hi.y.ceil() as i32)
            .intersect(&triangle_rect(self.mesh.tri_uvs(t as usize), self.geometry.resolution, self.geometry.resolution, KERNEL_EXPAND));
        self.tiles_in(rect)
    }

    /// Bin a batch of stamps by tile.
    pub fn bin(&self, stamps: &[Stamp]) -> BTreeMap<usize, TileWork> {
        let mut bins: BTreeMap<usize, TileWork> = BTreeMap::new();
        for (si, s) in stamps.iter().enumerate() {
            for t in self.candidates(s) {
                for tile in self.stamp_tiles(t, s) {
                    let w = bins.entry(tile).or_default();
                    w.tris.insert(t);
                    w.stamps.insert(si as u32);
                }
            }
        }
        bins
    }

    /// UV-rasterize triangles within one tile.
    pub fn rasterize_tile(&self, tile: usize, tris: impl IntoIterator<Item = u32>) -> Vec<TexelSample> {
        let res = self.geometry.resolution;
        let tx = self.geometry.tiles_x as usize;
        let (x0, y0) = ((tile % tx) as i32 * TILE_SIZE as i32, (tile / tx) as i32 * TILE_SIZE as i32);
        let clip = IRect::new(x0, y0, x0 + TILE_SIZE as i32, y0 + TILE_SIZE as i32);
        let mut out = Vec::new();
        for t in tris {
            let pos = self.mesh.tri_positions(t as usize);
            let ng = self.mesh.geometric_normal(t as usize);
            raster_triangle(self.mesh.tri_uvs(t as usize), res, res, clip, KERNEL_EXPAND, |h| {
                out.push(TexelSample {
                    idx: ((h.y - y0) as u32 * TILE_SIZE + (h.x - x0) as u32) as u16,
                    p: bary_point(&pos, h.bary),
                    ng,
                    uv: Vec2::new((h.x as f32 + 0.5) / res as f32, (h.y as f32 + 0.5) / res as f32),
                    tri: t,
                });
            });
        }
        out
    }

    /// Every texel sample of a tile that `camera` can see: the rasterized triangles of the tile
    /// (the geometry's tile bin) minus back-facing and occluded texels. For a fixed camera, mesh
    /// and depth map this never changes, so a stroke keeps it for all of its stamps.
    pub fn tile_samples(&self, tile: usize, camera: usize) -> Vec<TexelSample> {
        let tris = self.geometry.tile_triangles(tile).iter().copied().filter(|&t| self.in_set(t));
        let mut samples = self.rasterize_tile(tile, tris);
        samples.retain(|s| self.visible(camera, s));
        samples
    }

    pub(crate) fn visible(&self, camera: usize, s: &TexelSample) -> bool {
        if self.alignment == Alignment::Uv {
            return true;
        }
        let cam = &self.cameras[camera];
        if let Some(min_cos) = self.backface_cos
            && s.ng.dot(-cam.projection_dir(s.p)) < min_cos
        {
            return false;
        }
        self.depth[camera].visible(cam, s.p, s.ng)
    }

    /// Footprint (0..1 per tile texel) of one stamp on a tile's rasterized samples: visibility,
    /// back-face culling and the tip shape, without flow, stencil or stroke accumulation.
    pub fn footprints(&self, samples: &[TexelSample], st: &Stamp) -> Vec<f32> {
        let mut out = vec![0.0f32; TILE_TEXELS];
        let cam = self.cameras.get(st.camera);
        for s in samples {
            if !self.visible(st.camera, s) { continue; }
            let Some(cam) = cam else { continue };
            let a = st.footprint(self.alignment, cam, s.p, s.ng, s.uv, self.alpha);
            let slot = &mut out[s.idx as usize];
            if a > *slot { *slot = a; }
        }
        out
    }

    /// Orthonormal UV tangent frame `(T, B)` of a triangle (T toward +U, B toward +V with V up, the
    /// OpenGL convention of the normal maps), or `None` for a degenerate UV mapping.
    pub fn tri_frame(&self, tri: u32) -> Option<(Vec3, Vec3)> {
        let p = self.mesh.tri_positions(tri as usize);
        let uv = self.mesh.tri_uvs(tri as usize).map(|u| Vec2::new(u.x, 1.0 - u.y));
        let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
        let (d1, d2) = (uv[1] - uv[0], uv[2] - uv[0]);
        let det = d1.x * d2.y - d2.x * d1.y;
        if det.abs() < 1e-14 { return None; }
        let t = (e1 * d2.y - e2 * d1.y) / det;
        let b = (e2 * d1.x - e1 * d2.x) / det;
        let n = e1.cross(e2).normalize_or_zero();
        let t = (t - n * t.dot(n)).try_normalize()?;
        let b = (b - n * b.dot(n) - t * b.dot(t)).try_normalize()?;
        Some((t, b))
    }

    /// Convert a stamp-local slope vector (x right, y down, unrotated brush frame) to the tangent
    /// space of texel `s`.
    pub fn local_to_tangent(&self, st: &Stamp, v: Vec2, s: &TexelSample, frame: Option<(Vec3, Vec3)>) -> Option<Vec2> {
        if self.alignment == Alignment::Uv {
            // The local frame is UV space with V down.
            return Some(Vec2::new(v.x, -v.y));
        }
        let (t, b) = frame?;
        let _ = s;
        let w = st.tangent * v.x + st.bitangent * v.y;
        Some(Vec2::new(w.dot(t), w.dot(b)))
    }

    /// Image-stamp contribution of one stamp to a tile: per texel `[weight, v0, v1]` where the
    /// weight is the brush footprint (soft round edge) and `(v0, v1)` the stamp image's slope in
    /// the texel's tangent space (height stamps: `v0` = the height). Texels outside the stamp
    /// have weight 0. Where triangles overlap a texel, the strongest footprint wins.
    pub fn stamp_values(&self, samples: &[TexelSample], st: &Stamp, image: &subcraft_image::Bitmap, stamp: &crate::settings::ImageStamp) -> Vec<[f32; 3]> {
        use crate::image_stamp::{rotate, sample_height, sample_slope, to_local};
        use crate::settings::{StampKind, falloff};
        let mut out = vec![[0.0f32; 3]; TILE_TEXELS];
        let Some(cam) = self.cameras.get(st.camera) else { return out };
        let mut last: Option<(u32, Option<(Vec3, Vec3)>)> = None;
        for s in samples {
            if !self.visible(st.camera, s) { continue; }
            let Some(local) = st.local(self.alignment, cam, s.p, s.ng, s.uv, 1.0) else { continue };
            let r = rotate(local, -st.angle);
            let r = Vec2::new(r.x, r.y / st.roundness.clamp(0.01, 1.0));
            let a = falloff(r.length(), st.hardness);
            let slot = &mut out[s.idx as usize];
            if a <= 0.0 || a <= slot[0] { continue; }
            let p = r * 0.5 + Vec2::splat(0.5);
            let v = match stamp.kind {
                StampKind::Height => [sample_height(image, stamp, p, subcraft_image::Wrap::Clamp), 0.0],
                StampKind::Normal => {
                    let slope = sample_slope(image, stamp, p, subcraft_image::Wrap::Clamp);
                    let frame = match last { Some((t, f)) if t == s.tri => f, _ => { let f = self.tri_frame(s.tri); last = Some((s.tri, f)); f } };
                    match self.local_to_tangent(st, to_local(slope, st.angle), s, frame) {
                        Some(v) => [v.x, v.y],
                        None => continue,
                    }
                }
            };
            *slot = [a, v[0], v[1]];
        }
        out
    }

    /// Brush-stamp material mapping: record, per texel, where in the dab's image square it falls
    /// and how the dab's image axes turn into the texel's tangent space. Slot layout:
    /// `[footprint, u, v, tx_x, tx_y, ty_x, ty_y]` with `(u, v)` image coordinates (0..1, origin
    /// top-left) and `tx` / `ty` the tangent-space slopes of the image-frame unit slopes
    /// `(1, 0)` / `(0, 1)` (image x right, y up). The dab with the strongest footprint owns a
    /// texel; on a tie the later dab wins, so each new dab lies on top of the older ones except
    /// where only its soft rim reaches.
    pub fn lay_dab(&self, samples: &[TexelSample], st: &Stamp, acc: &mut [[f32; 7]]) {
        use crate::image_stamp::{rotate, to_local};
        let Some(cam) = self.cameras.get(st.camera) else { return };
        let reach = crate::stamp::reach(self.alpha.is_some());
        let mut last: Option<(u32, Option<(Vec3, Vec3)>)> = None;
        for s in samples {
            if !self.visible(st.camera, s) { continue; }
            let a = st.footprint(self.alignment, cam, s.p, s.ng, s.uv, self.alpha);
            let slot = &mut acc[s.idx as usize];
            if a <= 0.0 || a < slot[0] { continue; }
            let Some(local) = st.local(self.alignment, cam, s.p, s.ng, s.uv, reach) else { continue };
            let r = rotate(local, -st.angle);
            let r = Vec2::new(r.x, r.y / st.roundness.clamp(0.01, 1.0));
            let p = r * 0.5 + Vec2::splat(0.5);
            let frame = match last { Some((t, f)) if t == s.tri => f, _ => { let f = self.tri_frame(s.tri); last = Some((s.tri, f)); f } };
            let tx = self.local_to_tangent(st, to_local([1.0, 0.0], st.angle), s, frame);
            let ty = self.local_to_tangent(st, to_local([0.0, 1.0], st.angle), s, frame);
            let (Some(tx), Some(ty)) = (tx, ty) else { continue };
            *slot = [a, p.x, p.y, tx.x, tx.y, ty.x, ty.y];
        }
    }

    /// Stencil paint factor (0..1) of a texel sample: through the 2D view for UV strokes, else
    /// through the main camera (the stencil is fixed to the view, even for mirrored stamps). 1
    /// without a stencil.
    pub fn stencil_factor(&self, s: &TexelSample) -> f32 {
        let Some(st) = self.stencil else { return 1.0 };
        if let Some(view) = self.stencil_uv {
            return st.value_at(view.to_view(s.uv), view.viewport);
        }
        match self.cameras.first() {
            Some(cam) => cam.project(s.p).map_or(0.0, |q| st.value_at(q.truncate(), cam.viewport)),
            None => 1.0,
        }
    }

    /// Accumulate the given stamps into a tile's stroke coverage (`TILE_TEXELS` values).
    pub fn accumulate(&self, samples: &[TexelSample], stamps: &[Stamp], tile_stamps: &BTreeSet<u32>, cov: &mut [f32]) {
        debug_assert_eq!(cov.len(), TILE_TEXELS);
        let mut vis: Vec<Option<Vec<bool>>> = vec![None; self.cameras.len()];
        let mut stamp_a = vec![0.0f32; TILE_TEXELS];
        // Stencil factor per sample: the stencil is fixed to the main view, even for mirrored
        // (symmetry) stamps, like a sheet laid over the screen.
        let stencil: Option<Vec<f32>> = self.stencil.map(|_| samples.iter().map(|s| self.stencil_factor(s)).collect());
        for &si in tile_stamps {
            let st = &stamps[si as usize];
            let v = vis[st.camera].get_or_insert_with(|| samples.iter().map(|s| self.visible(st.camera, s)).collect());
            let cam = &self.cameras[st.camera];
            stamp_a.fill(0.0);
            for (k, (s, &ok)) in samples.iter().zip(v.iter()).enumerate() {
                if !ok {
                    continue;
                }
                let mut a = st.footprint(self.alignment, cam, s.p, s.ng, s.uv, self.alpha);
                if let Some(f) = &stencil {
                    a *= f[k];
                }
                let slot = &mut stamp_a[s.idx as usize];
                if a > *slot {
                    *slot = a;
                }
            }
            for (c, &a) in cov.iter_mut().zip(&stamp_a) {
                let a = a * st.flow;
                if a > 0.0 {
                    *c = self.stamp_blend.combine_capped(*c, a, st.ceiling);
                }
            }
        }
    }

    /// [`KernelInput::accumulate`] on pre-filtered samples: `per_camera[c]` holds the visible
    /// samples of the tile for camera `c` ([`KernelInput::tile_samples`]), `None` if no stamp
    /// of that camera touches it. Same coverage as `accumulate`, without rasterizing or testing
    /// visibility again.
    pub fn accumulate_visible(&self, per_camera: &[Option<&[TexelSample]>], stamps: &[Stamp], tile_stamps: &BTreeSet<u32>, cov: &mut [f32]) {
        debug_assert_eq!(cov.len(), TILE_TEXELS);
        let mut stamp_a = vec![0.0f32; TILE_TEXELS];
        let mut stencil: Vec<Option<Vec<f32>>> = vec![None; per_camera.len()];
        for &si in tile_stamps {
            let st = &stamps[si as usize];
            let Some(samples) = per_camera[st.camera] else { continue };
            let cam = &self.cameras[st.camera];
            let factors = self.stencil.map(|_| stencil[st.camera].get_or_insert_with(|| samples.iter().map(|s| self.stencil_factor(s)).collect()));
            stamp_a.fill(0.0);
            for (k, s) in samples.iter().enumerate() {
                let mut a = st.footprint(self.alignment, cam, s.p, s.ng, s.uv, self.alpha);
                if let Some(f) = &factors {
                    a *= f[k];
                }
                let slot = &mut stamp_a[s.idx as usize];
                if a > *slot {
                    *slot = a;
                }
            }
            for (c, &a) in cov.iter_mut().zip(&stamp_a) {
                let a = a * st.flow;
                if a > 0.0 {
                    *c = self.stamp_blend.combine_capped(*c, a, st.ceiling);
                }
            }
        }
    }
}
