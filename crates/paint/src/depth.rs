//! CPU camera depth map for paint visibility (no GPU readback needed).
//!
//! Stores linear view depth per pixel. Perspective-correct interpolation: `depth/w` and `1/w`
//! are screen-linear for both perspective and orthographic projections.

use std::sync::Arc;

use glam::{Vec2, Vec3};
use parking_lot::Mutex;
use subcraft_mesh::Mesh;

use crate::camera::Camera;

pub struct DepthMap {
    pub width: u32,
    pub height: u32,
    /// Linear view depth; `f32::INFINITY` where nothing was rasterized.
    pub depth: Vec<f32>,
    /// Constant part of the visibility bias (object units).
    pub bias: f32,
}

impl DepthMap {
    /// Rasterize every triangle of `mesh` (all texture sets occlude).
    pub fn render(mesh: &Mesh, camera: &Camera) -> Self {
        let (w, h) = (camera.viewport[0].max(1), camera.viewport[1].max(1));
        let mut depth = vec![f32::INFINITY; (w * h) as usize];
        let vp = camera.view_proj();
        for t in 0..mesh.triangle_count() {
            let p = mesh.tri_positions(t);
            let clip = p.map(|v| vp * v.extend(1.0));
            if clip.iter().any(|c| c.w <= 1e-6 || c.z < 0.0) {
                continue; // crosses the near plane or the eye: skipped (no clipping)
            }
            let s = clip.map(|c| camera.ndc_to_screen(Vec2::new(c.x / c.w, c.y / c.w)));
            let inv_w = clip.map(|c| 1.0 / c.w);
            let d_w = [camera.view_depth(p[0]) * inv_w[0], camera.view_depth(p[1]) * inv_w[1], camera.view_depth(p[2]) * inv_w[2]];
            let area = (s[1] - s[0]).perp_dot(s[2] - s[0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let min = s[0].min(s[1]).min(s[2]);
            let max = s[0].max(s[1]).max(s[2]);
            let x0 = (min.x - 0.5).ceil().max(0.0) as u32;
            let y0 = (min.y - 0.5).ceil().max(0.0) as u32;
            let x1 = ((max.x - 0.5).floor() as i64).min(w as i64 - 1);
            let y1 = ((max.y - 0.5).floor() as i64).min(h as i64 - 1);
            if x1 < x0 as i64 || y1 < y0 as i64 {
                continue;
            }
            for y in y0..=y1 as u32 {
                for x in x0..=x1 as u32 {
                    let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let b0 = (s[2] - s[1]).perp_dot(q - s[1]) / area;
                    let b1 = (s[0] - s[2]).perp_dot(q - s[2]) / area;
                    let b2 = 1.0 - b0 - b1;
                    if b0 < 0.0 || b1 < 0.0 || b2 < 0.0 {
                        continue;
                    }
                    let iw = b0 * inv_w[0] + b1 * inv_w[1] + b2 * inv_w[2];
                    let d = (b0 * d_w[0] + b1 * d_w[1] + b2 * d_w[2]) / iw;
                    let o = (y * w + x) as usize;
                    if d < depth[o] {
                        depth[o] = d;
                    }
                }
            }
        }
        Self { width: w, height: h, depth, bias: 1e-4 * mesh.bounds.diagonal() }
    }

    #[inline]
    fn at(&self, x: i64, y: i64) -> f32 {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return f32::INFINITY;
        }
        self.depth[(y as u32 * self.width + x as u32) as usize]
    }

    /// True if surface point `p` with geometric normal `n` is not hidden behind other geometry.
    /// Points outside the viewport are never visible.
    ///
    /// Tangent-plane test (issue #805): the point's own surface plane is extended to the centres
    /// of the 2×2 pixels around its projection, and the point is visible when the nearest surface
    /// stored at one of those pixels is not in front of that plane there. A flat triangle's own
    /// pixels match its plane exactly, so no slope-sized bias is needed: the old test allowed two
    /// pixels' depth extent times the slope (centimetres on a character, far more at grazing
    /// angles) and counted any background pixel among the four as "visible", so strokes bled
    /// through thin shells, layered clothes and the edges of thin parts.
    pub fn visible(&self, camera: &Camera, p: Vec3, n: Vec3) -> bool {
        let Some(s) = camera.project(p) else { return false };
        if s.x < 0.0 || s.y < 0.0 || s.x >= self.width as f32 || s.y >= self.height as f32 {
            return false;
        }
        let (fx, fy) = ((s.x - 0.5).floor() as i64, (s.y - 0.5).floor() as i64);
        let cos = n.dot(-camera.projection_dir(p)).abs().max(0.05);
        let tan = (1.0 - cos * cos).max(0.0).sqrt() / cos;
        let pixel = 1.0 / camera.pixels_per_unit(s.z);
        // Never extrapolate further than the old slope allowance (grazing planes are unstable).
        let reach = 2.0 * pixel * tan;
        // Rounding and the neighbouring triangles of a curved surface: a quarter pixel.
        let tolerance = self.bias + 0.25 * pixel + 1e-5 * s.z;
        let plane = TangentPlane::new(camera, p, n);
        let mut covered = false;
        for (x, y) in [(fx, fy), (fx + 1, fy), (fx, fy + 1), (fx + 1, fy + 1)] {
            let stored = self.at(x, y);
            if stored.is_infinite() {
                continue; // background says nothing about this point
            }
            covered = true;
            let centre = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let own = plane.depth_at(camera, centre).map_or(s.z, |d| s.z + (d - s.z).clamp(-reach, reach));
            if own <= stored + tolerance {
                return true;
            }
        }
        // Nothing rasterized around it (a sub-pixel sliver): nothing hides it either.
        !covered
    }
}

/// A surface point's tangent plane in view space, for the depth the plane has under a pixel.
struct TangentPlane {
    normal: Vec3,
    offset: f32,
}

impl TangentPlane {
    fn new(camera: &Camera, p: Vec3, n: Vec3) -> Self {
        let normal = camera.view.transform_vector3(n);
        Self { normal, offset: normal.dot(camera.view.transform_point3(p)) }
    }

    /// View depth of the plane under screen position `screen` (`None` when the pixel's ray runs
    /// along the plane).
    fn depth_at(&self, camera: &Camera, screen: Vec2) -> Option<f32> {
        let ndc = Vec2::new(2.0 * screen.x / camera.viewport[0] as f32 - 1.0, 1.0 - 2.0 * screen.y / camera.viewport[1] as f32);
        let m = &camera.proj;
        let (n, k) = (self.normal, self.offset);
        if camera.is_orthographic() {
            // x = (ndc - m03) / m00 at every depth; the ray runs along -Z.
            if n.z.abs() < 1e-8 { return None; }
            let x = (ndc.x - m.w_axis.x) / m.x_axis.x;
            let y = (ndc.y - m.w_axis.y) / m.y_axis.y;
            return Some((n.x * x + n.y * y - k) / n.z);
        }
        // Perspective: the ray through the pixel is t * d with d.z = -1, so t is the view depth.
        let d = Vec3::new((ndc.x + m.z_axis.x) / m.x_axis.x, (ndc.y + m.z_axis.y) / m.y_axis.y, -1.0);
        let denom = n.dot(d);
        if denom.abs() < 1e-8 { return None; }
        let t = k / denom;
        (t > 0.0).then_some(t)
    }
}

/// Depth maps cached per camera; a camera change renders a new map. Holds a few entries so the
/// mirrored cameras of symmetry painting stay cached alongside the main one.
pub struct DepthCache {
    entries: Mutex<Vec<(Camera, Arc<DepthMap>)>>,
}

const CACHE_ENTRIES: usize = 8;

impl Default for DepthCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DepthCache {
    pub fn new() -> Self {
        Self { entries: Mutex::new(Vec::new()) }
    }

    pub fn get(&self, mesh: &Mesh, camera: &Camera) -> Arc<DepthMap> {
        let mut e = self.entries.lock();
        if let Some(pos) = e.iter().position(|(c, _)| c == camera) {
            let entry = e.remove(pos);
            let map = entry.1.clone();
            e.push(entry);
            return map;
        }
        let map = Arc::new(DepthMap::render(mesh, camera));
        if e.len() >= CACHE_ENTRIES {
            e.remove(0);
        }
        e.push((*camera, map.clone()));
        map
    }

    /// Depth maps for every camera of a stroke (view + symmetry copies). Missing maps render in
    /// parallel; the cache grows to hold all of them so radial copies stay cached for the whole
    /// stroke, and shrinks back to the default size on the next smaller request.
    pub fn get_all(&self, mesh: &Mesh, cameras: &[Camera]) -> Vec<Arc<DepthMap>> {
        use rayon::prelude::*;
        let capacity = CACHE_ENTRIES.max(cameras.len());
        let missing: Vec<Camera> = {
            let e = self.entries.lock();
            let mut m: Vec<Camera> = Vec::new();
            for c in cameras {
                if !e.iter().any(|(k, _)| k == c) && !m.contains(c) { m.push(*c); }
            }
            m
        };
        let rendered: Vec<(Camera, Arc<DepthMap>)> = missing.par_iter().map(|c| (*c, Arc::new(DepthMap::render(mesh, c)))).collect();
        let mut e = self.entries.lock();
        e.extend(rendered);
        // Most recently requested last, in request order.
        for c in cameras {
            if let Some(pos) = e.iter().rposition(|(k, _)| k == c) {
                let entry = e.remove(pos);
                e.push(entry);
            }
        }
        while e.len() > capacity {
            e.remove(0);
        }
        cameras.iter().map(|c| e.iter().rfind(|(k, _)| k == c).map(|(_, m)| m.clone()).expect("rendered above")).collect()
    }

    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop all maps (the mesh changed).
    pub fn clear(&self) {
        self.entries.lock().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use subcraft_mesh::primitives;

    #[test]
    fn cube_depth_and_visibility() {
        let mesh = primitives::cube(2.0);
        let cam = Camera::perspective(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [128, 128]);
        let map = DepthMap::render(&mesh, &cam);
        let center = map.depth[(64 * 128 + 64) as usize];
        assert!((center - 4.0).abs() < 1e-3, "front face at depth 4, got {center}");
        assert!(map.depth[0].is_infinite());
        assert!(map.visible(&cam, Vec3::new(0.2, 0.1, 1.0), Vec3::Z));
        assert!(!map.visible(&cam, Vec3::new(0.2, 0.1, -1.0), -Vec3::Z), "back face hidden");
    }

    /// Two facing quads `gap` apart along Z, both facing +Z (a jacket over a shirt).
    fn layers(gap: f32) -> Mesh {
        use subcraft_mesh::mesh::{Corner, MeshBuilder};
        let mut b = MeshBuilder::new("Layers");
        let m = b.material("Layers");
        for z in [0.0, -gap] {
            let c = |x: f32, y: f32| Corner { position: Vec3::new(x, y, z), normal: Some(Vec3::Z), uv: Some(Vec2::new(x * 0.5 + 0.5, y * 0.5 + 0.5)) };
            b.push_triangle(m, [c(-1.0, -1.0), c(1.0, -1.0), c(1.0, 1.0)]);
            b.push_triangle(m, [c(-1.0, -1.0), c(1.0, 1.0), c(-1.0, 1.0)]);
        }
        b.build().unwrap()
    }

    #[test]
    fn a_layer_close_behind_another_is_hidden_from_every_angle() {
        let mesh = layers(0.004);
        for (eye, what) in [(Vec3::new(0.0, 0.0, 5.0), "head-on"), (Vec3::new(4.0, 0.0, 2.0), "at 63 degrees"), (Vec3::new(5.0, 0.0, 0.6), "grazing")] {
            let cam = Camera::perspective(eye, Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [512, 512]);
            let map = DepthMap::render(&mesh, &cam);
            let mut front = 0;
            let mut back = 0;
            let mut tested = 0;
            for i in 0..21 {
                for j in 0..21 {
                    let (x, y) = (-0.8 + 0.08 * i as f32, -0.8 + 0.08 * j as f32);
                    tested += 1;
                    front += map.visible(&cam, Vec3::new(x, y, 0.0), Vec3::Z) as u32;
                    back += map.visible(&cam, Vec3::new(x, y, -0.004), Vec3::Z) as u32;
                }
            }
            assert_eq!(front, tested, "{what}: the outer layer is visible everywhere");
            assert_eq!(back, 0, "{what}: the inner layer 0.004 behind never shows through");
        }
    }

    #[test]
    fn a_smooth_sphere_sees_all_of_its_front() {
        let mesh = primitives::uv_sphere(1.0, 48, 24);
        let cam = Camera::perspective(Vec3::new(0.0, 0.3, 4.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [400, 400]);
        let map = DepthMap::render(&mesh, &cam);
        let (mut visible, mut facing, mut hidden_back) = (0, 0, 0);
        for t in 0..mesh.triangle_count() {
            let p = mesh.tri_positions(t);
            let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize();
            // Points across the whole triangle, edges included (creases between triangles).
            for (a, b) in [(0.33, 0.33), (0.05, 0.05), (0.9, 0.05), (0.05, 0.9), (0.5, 0.0), (0.0, 0.5), (0.5, 0.5)] {
                let q = p[0] + (p[1] - p[0]) * a + (p[2] - p[0]) * b;
                let facing_cam = n.dot(-cam.projection_dir(q)) > 0.0;
                let v = map.visible(&cam, q, n);
                if facing_cam { facing += 1; visible += v as u32; } else if !v { hidden_back += 1; }
            }
        }
        assert!(visible as f32 >= facing as f32 * 0.995, "front of a convex mesh is visible: {visible} of {facing}");
        assert!(hidden_back > 0);
    }

    #[test]
    fn orthographic_planes_match_the_rasterized_depth() {
        let mesh = layers(0.004);
        let cam = Camera::orthographic(Vec3::new(3.0, 1.0, 4.0), Vec3::ZERO, Vec3::Y, 1.0, 0.1, 50.0, [512, 512]);
        let map = DepthMap::render(&mesh, &cam);
        assert!(map.visible(&cam, Vec3::new(0.3, -0.2, 0.0), Vec3::Z));
        assert!(!map.visible(&cam, Vec3::new(0.3, -0.2, -0.004), Vec3::Z));
    }

    #[test]
    fn cache_reuses_until_camera_changes() {
        let mesh = primitives::cube(2.0);
        let cache = DepthCache::new();
        let a = Camera::perspective(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [64, 64]);
        let m1 = cache.get(&mesh, &a);
        assert!(Arc::ptr_eq(&m1, &cache.get(&mesh, &a)));
        let b = Camera { viewport: [64, 32], ..a };
        assert!(!Arc::ptr_eq(&m1, &cache.get(&mesh, &b)));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn get_all_keeps_every_radial_copy_cached_and_shrinks_back() {
        let mesh = primitives::cube(2.0);
        let cache = DepthCache::new();
        let view = Camera::perspective(Vec3::new(0.0, 0.5, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [48, 48]);
        let cams: Vec<Camera> = (0..12).map(|k| view.rotated(Vec3::Y, Vec3::ZERO, k as f32 * 0.5)).collect();
        let first = cache.get_all(&mesh, &cams);
        assert_eq!(cache.len(), 12, "all copies cached, beyond the default size");
        let again = cache.get_all(&mesh, &cams);
        assert!(first.iter().zip(&again).all(|(a, b)| Arc::ptr_eq(a, b)), "second dab reuses every map");
        for (c, m) in cams.iter().zip(&first) {
            assert_eq!(m.depth, DepthMap::render(&mesh, c).depth, "parallel render matches the serial one");
        }
        let view_map = cache.get_all(&mesh, &cams[..1]);
        assert!(Arc::ptr_eq(&view_map[0], &first[0]));
        assert_eq!(cache.len(), CACHE_ENTRIES);
    }
}
