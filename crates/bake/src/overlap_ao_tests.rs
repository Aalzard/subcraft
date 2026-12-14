use glam::{Vec2, Vec3};
use subcraft_core::MeshMapKind;
use subcraft_mesh::{Bvh, Corner, MeshBuilder};

use super::*;

const RES: u32 = 32;

/// Two floors sharing one UV island (stacked islands): the first one under a card that hides it,
/// the second one open. Returns the centre AO texel and the bake warnings.
fn stacked_floors(maps: Vec<MeshMapKind>) -> (Option<f32>, Vec<String>) {
    let mut b = MeshBuilder::new("scene");
    let floor = b.material("floor");
    let card = b.material("card");
    let c = |x: f32, y: f32, z: f32, n: Vec3| Corner { position: Vec3::new(x, y, z), normal: Some(n), uv: Some(Vec2::new((x + 1.0) / 2.0, (z.rem_euclid(10.0) + 1.0) / 2.0)) };
    let up = Vec3::Y;
    // The buried copy comes first, so it is the one a texel picks without the overlap pass.
    for z0 in [0.0f32, 10.0] {
        b.push_triangle(floor, [c(-1.0, 0.0, z0 - 1.0, up), c(-1.0, 0.0, z0 + 1.0, up), c(1.0, 0.0, z0 + 1.0, up)]);
        b.push_triangle(floor, [c(-1.0, 0.0, z0 - 1.0, up), c(1.0, 0.0, z0 + 1.0, up), c(1.0, 0.0, z0 - 1.0, up)]);
    }
    let (n, y) = (-up, 0.1);
    for t in [[c(-1.0, y, -1.0, n), c(1.0, y, 1.0, n), c(-1.0, y, 1.0, n)], [c(-1.0, y, -1.0, n), c(1.0, y, -1.0, n), c(1.0, y, 1.0, n)]] {
        b.push_triangle(card, t);
    }
    let mesh = b.build_for_baking().unwrap();
    let bvh = Bvh::build(&mesh);
    let input = BakeInput { low: Geometry { mesh: &mesh, bvh: &bvh }, high: None, material_slot: 0 };
    let s = BakeSettings { size: RES, maps, ao_samples: 64, ao_distance: 0.5, use_gpu: false, ..BakeSettings::default() };
    let progress = Progress::new();
    let out = bake(&input, &s, &progress).unwrap();
    (out.get(&MeshMapKind::AmbientOcclusion).map(|ao| ao.get(RES / 2, RES / 2)[0]), progress.warnings())
}

#[test]
fn stacked_uv_islands_keep_the_open_copy_in_ao() {
    let (ao, warnings) = stacked_floors(vec![MeshMapKind::AmbientOcclusion]);
    let ao = ao.unwrap();
    assert!(ao > 0.99, "the hidden copy printed its occlusion on the shared texels: {ao}");
    assert!(warnings.iter().any(|w| w.contains("UVs overlap")), "{warnings:?}");
}

#[test]
fn island_borders_are_not_overlaps() {
    // One floor alone: its two triangles share an edge across the island, which is no overlap.
    let mut b = MeshBuilder::new("floor");
    let m = b.material("floor");
    let c = |x: f32, z: f32| Corner { position: Vec3::new(x, 0.0, z), normal: Some(Vec3::Y), uv: Some(Vec2::new((x + 1.0) / 2.0, (z + 1.0) / 2.0)) };
    b.push_triangle(m, [c(-1.0, -1.0), c(-1.0, 1.0), c(1.0, 1.0)]);
    b.push_triangle(m, [c(-1.0, -1.0), c(1.0, 1.0), c(1.0, -1.0)]);
    let mesh = b.build().unwrap();
    let samples = surface::texels(&mesh, 0, 64);
    assert!(surface::overlapping_texels(&mesh, 0, 64, &samples).is_empty());
    // Without an AO map the overlap pass is skipped and nothing is reported.
    let (ao, warnings) = stacked_floors(vec![MeshMapKind::Curvature]);
    assert!(ao.is_none() && warnings.is_empty(), "{warnings:?}");
}
