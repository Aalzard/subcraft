//! Low poly models baked on themselves (no high poly): facets, flipped faces.

use subcraft_core::MeshMapKind;
use subcraft_mesh::{Bvh, Mesh, primitives};

use super::*;

const RES: u32 = 128;

fn bake_self(mesh: &Mesh, maps: &[MeshMapKind]) -> BTreeMap<MeshMapKind, TiledImage> {
    let bvh = Bvh::build(mesh);
    let input = BakeInput { low: Geometry { mesh, bvh: &bvh }, high: None, material_slot: 0 };
    let s = BakeSettings { size: RES, maps: maps.to_vec(), ao_samples: 64, use_gpu: false, ..BakeSettings::default() };
    bake(&input, &s, &Progress::new()).unwrap()
}

/// A smooth shaded low poly sphere whose every third triangle has its winding reversed (the
/// shading normals still point out), as models with flipped faces arrive from other tools.
fn sphere_with_flipped_faces() -> Mesh {
    let mut mesh = primitives::uv_sphere(1.0, 12, 8);
    for t in (0..mesh.triangle_count()).step_by(3) {
        mesh.indices.swap(3 * t + 1, 3 * t + 2);
    }
    mesh
}

/// Nothing occludes the outside of a sphere: a flipped face must not bake as a black triangle.
#[test]
fn ao_of_flipped_faces_follows_the_shading_normal() {
    let mesh = sphere_with_flipped_faces();
    let flipped = (0..mesh.triangle_count()).filter(|&t| mesh.geometric_normal(t).dot(mesh.normals[mesh.tri(t)[0] as usize]) < 0.0).count();
    assert!(flipped > 20, "test mesh has flipped faces ({flipped})");
    let ao = &bake_self(&mesh, &[MeshMapKind::AmbientOcclusion])[&MeshMapKind::AmbientOcclusion];
    for t in texels(&mesh, 0, RES) {
        let v = ao.get(t.index % RES, t.index / RES)[0];
        assert!(v > 0.97, "sphere texel on triangle {} baked AO {v}", t.tri);
    }
}
