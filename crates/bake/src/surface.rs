//! Low-poly surface samples per texel of a texture set (what every baker starts from).

use glam::{Vec2, Vec3, Vec4};
use subcraft_core::IRect;
use subcraft_mesh::Mesh;
use subcraft_mesh::uv_raster::raster_triangle;

/// Rim (texels) baked around islands so bilinear filtering never reads unbaked gutter.
pub const BAKE_EXPAND: f32 = 1.0;

#[derive(Clone, Copy, Debug)]
pub struct Texel {
    pub index: u32,
    pub tri: u32,
    pub position: Vec3,
    pub normal: Vec3,
    /// xyz tangent, w bitangent sign (MikkTSpace).
    pub tangent: Vec4,
    pub geometric_normal: Vec3,
}

/// All covered texels of `material_slot` at `size`² (inside texels win over rim texels).
pub fn texels(mesh: &Mesh, material_slot: u32, size: u32) -> Vec<Texel> {
    let n = (size * size) as usize;
    let mut best: Vec<(f32, u32, [f32; 3])> = vec![(f32::INFINITY, u32::MAX, [0.0; 3]); n];
    let full = IRect::from_size(size, size);
    for t in mesh.material_triangles(material_slot) {
        let uv: [Vec2; 3] = mesh.tri_uvs(t);
        raster_triangle(uv, size, size, full, BAKE_EXPAND, |h| {
            let i = (h.y as u32 * size + h.x as u32) as usize;
            let d = h.distance.max(0.0);
            if d < best[i].0 {
                best[i] = (d, t as u32, h.bary);
            }
        });
    }
    best.iter()
        .enumerate()
        .filter(|(_, b)| b.1 != u32::MAX)
        .map(|(i, &(_, tri, bary))| {
            let sp = mesh.interpolate(tri as usize, bary[1], bary[2]);
            // The face's outside is where its shading normal points. A face wound the other way
            // (flipped faces from another tool) would otherwise start its rays under the surface
            // and bake as a dark patch.
            let geometric_normal = if sp.geometric_normal.dot(sp.normal) < 0.0 { -sp.geometric_normal } else { sp.geometric_normal };
            Texel {
                index: i as u32,
                tri,
                position: sp.position,
                normal: sp.normal,
                tangent: sp.tangent,
                geometric_normal,
            }
        })
        .collect()
}

/// How deep (texels) inside two triangles a texel centre must be for their UVs to overlap.
const OVERLAP_DEPTH: f32 = 0.3;

/// The other surfaces of texels where UV islands overlap (stacked or mirrored islands):
/// for every texel of `primary` (from [`texels`], sorted by index) whose centre lies well inside
/// more than one triangle, a sample of each triangle it did not pick. Triangles that only share
/// an edge never overlap here.
pub fn overlapping_texels(mesh: &Mesh, material_slot: u32, size: u32, primary: &[Texel]) -> Vec<Texel> {
    let n = (size * size) as usize;
    let full = IRect::from_size(size, size);
    let deep = |mut visit: Box<dyn FnMut(usize, u32, [f32; 3]) + '_>| {
        for t in mesh.material_triangles(material_slot) {
            let uv: [Vec2; 3] = mesh.tri_uvs(t);
            raster_triangle(uv, size, size, full, 0.0, |h| {
                if h.inside && h.distance < -OVERLAP_DEPTH {
                    visit((h.y as u32 * size + h.x as u32) as usize, t as u32, h.bary);
                }
            });
        }
    };
    let mut count = vec![0u8; n];
    deep(Box::new(|i, _, _| count[i] = count[i].saturating_add(1)));
    if !count.iter().any(|&c| c > 1) {
        return Vec::new();
    }
    let picked = |i: usize| primary.binary_search_by_key(&(i as u32), |t| t.index).ok().map(|k| primary[k].tri);
    let mut out = Vec::new();
    deep(Box::new(|i, tri, bary| {
        if count[i] > 1 && picked(i) != Some(tri) {
            let sp = mesh.interpolate(tri as usize, bary[1], bary[2]);
            out.push(Texel { index: i as u32, tri, position: sp.position, normal: sp.normal, tangent: sp.tangent, geometric_normal: sp.geometric_normal });
        }
    }));
    out
}

/// Deterministic per-texel random number in [0, 1).
#[inline]
pub fn hash01(a: u32, b: u32) -> f32 {
    let mut x = (a as u64) << 32 | b as u64;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

/// Cosine-weighted hemisphere directions around `n`: Hammersley points rotated per texel.
pub fn cosine_directions(n: Vec3, count: u32, rotation: f32, out: &mut Vec<Vec3>) {
    out.clear();
    let (t, b) = n.any_orthonormal_pair();
    for i in 0..count {
        let u = (i as f32 + 0.5) / count as f32;
        let v = (i.reverse_bits() as f32 / 4_294_967_296.0 + rotation).fract();
        let r = u.sqrt();
        let phi = std::f32::consts::TAU * v;
        let d = t * (r * phi.cos()) + b * (r * phi.sin()) + n * (1.0 - u).max(0.0).sqrt();
        out.push(d.normalize_or(n));
    }
}

/// Directions in a cone around `n` with a full opening angle of `spread_degrees` (180 = the
/// hemisphere): Hammersley points rotated per texel, cosine-weighted or uniform over the cone's
/// solid angle.
pub fn cone_directions(n: Vec3, count: u32, rotation: f32, spread_degrees: f32, uniform: bool, out: &mut Vec<Vec3>) {
    out.clear();
    let (t, b) = n.any_orthonormal_pair();
    let half = (spread_degrees.clamp(1.0, 180.0) * 0.5).to_radians();
    let (sin_max, cos_max) = (half.sin(), half.cos());
    for i in 0..count {
        let u = (i as f32 + 0.5) / count as f32;
        let v = (i.reverse_bits() as f32 / 4_294_967_296.0 + rotation).fract();
        // Cosine weighting: sin² of the angle is uniform; uniform: its cosine is.
        let (sin, cos) = if uniform {
            let c = 1.0 - u * (1.0 - cos_max);
            ((1.0 - c * c).max(0.0).sqrt(), c)
        } else {
            let s2 = u * sin_max * sin_max;
            (s2.sqrt(), (1.0 - s2).max(0.0).sqrt())
        };
        let phi = std::f32::consts::TAU * v;
        out.push((t * (sin * phi.cos()) + b * (sin * phi.sin()) + n * cos).normalize_or(n));
    }
}
