//! Low-on-low bake check: bakes ambient occlusion and curvature of a model onto itself and renders
//! them on the model from two sides (no lighting, the map value only), to spot speckles, facet
//! lines and seam artifacts.
//! `cargo run --release -p subcraft-bake --example lowpoly_maps -- <model|lowsphere|lowtorus|flipsphere|crate> <out.png> [size]`
use glam::{Vec2, Vec3};
use subcraft_bake::{BakeInput, BakeSettings, Geometry, Progress, bake};
use subcraft_core::MeshMapKind;
use subcraft_image::{FileFormat, TiledImage, save_image};
use subcraft_mesh::{Bvh, Mesh, primitives};

fn bilinear(img: &TiledImage, uv: Vec2) -> f32 {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let x = (uv.x * w - 0.5).clamp(0.0, w - 1.0);
    let y = (uv.y * h - 0.5).clamp(0.0, h - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(img.width() - 1), (y0 + 1).min(img.height() - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let g = |x, y| img.get(x, y)[0];
    (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy) + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy
}

fn load(name: &str) -> Mesh {
    let mut m = match name {
        "lowsphere" => primitives::uv_sphere(1.0, 12, 8),
        "lowtorus" => primitives::torus(0.8, 0.35, 16, 8),
        "crate" => primitives::sample_crate(),
        // Every third face wound against its normals (flipped faces from another tool).
        "flipsphere" => {
            let mut m = primitives::uv_sphere(1.0, 12, 8);
            for t in (0..m.triangle_count()).step_by(3) {
                m.indices.swap(3 * t + 1, 3 * t + 2);
            }
            m
        }
        path => subcraft_mesh::import_mesh(std::path::Path::new(path)).expect("import").mesh,
    };
    let (c, e) = (m.bounds.center(), m.bounds.extent().max_element().max(1e-6));
    for p in &mut m.positions {
        *p = (*p - c) * (2.0 / e);
    }
    m.bounds = subcraft_mesh::mesh::Aabb::from_points(m.positions.iter().copied());
    m
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mesh = load(&args[0]);
    let out = &args[1];
    let size: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1024);
    let bvh = Bvh::build(&mesh);
    let slots: Vec<u32> = (0..mesh.materials.len() as u32).collect();
    let mut maps = Vec::new();
    for &slot in &slots {
        let input = BakeInput { low: Geometry { mesh: &mesh, bvh: &bvh }, high: None, material_slot: slot };
        let settings = BakeSettings { size, maps: vec![MeshMapKind::AmbientOcclusion, MeshMapKind::Curvature], use_gpu: false, ..BakeSettings::default() };
        let progress = Progress::new();
        maps.push(bake(&input, &settings, &progress).expect("bake"));
        for r in progress.reports() { println!("{:?} {}", r.kind, r.backend); }
    }
    for kind in [MeshMapKind::AmbientOcclusion, MeshMapKind::Curvature] {
        let mut v: Vec<f32> = Vec::new();
        for m in &maps { let i = &m[&kind]; for y in 0..i.height() { for x in 0..i.width() { v.push(i.get(x, y)[0]); } } }
        v.sort_by(f32::total_cmp);
        let q = |f: f32| v[((v.len() - 1) as f32 * f) as usize];
        println!("{kind:?}: min {:.3} p1 {:.3} p10 {:.3} p50 {:.3} p90 {:.3} max {:.3}", q(0.0), q(0.01), q(0.1), q(0.5), q(0.9), q(1.0));
    }
    let (cw, ch) = (900u32, 900u32);
    let views = [Vec3::new(1.5, 0.9, 1.9), Vec3::new(-1.7, 0.5, -1.6)];
    let kinds = [MeshMapKind::AmbientOcclusion, MeshMapKind::Curvature];
    let w = cw * views.len() as u32;
    let mut px = vec![0.0f32; (w * ch * kinds.len() as u32) as usize];
    for (row, kind) in kinds.iter().enumerate() {
        for (col, eye) in views.iter().enumerate() {
            let forward = (-*eye).normalize();
            let right = forward.cross(Vec3::Y).normalize();
            let up = right.cross(forward);
            for y in 0..ch {
                for x in 0..cw {
                    let ndc = Vec2::new((x as f32 + 0.5) / cw as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / ch as f32 * 2.0);
                    let dir = (forward + right * ndc.x * 0.5 + up * ndc.y * 0.5).normalize();
                    let v = match bvh.intersect(*eye, dir, 0.0, 100.0) {
                        Some(hit) => {
                            let p = mesh.interpolate(hit.tri as usize, hit.u, hit.v);
                            let slot = mesh.tri_material[hit.tri as usize] as usize;
                            bilinear(&maps[slot][kind], p.uv).powf(1.0 / 2.2)
                        }
                        None => 0.12,
                    };
                    px[(((row as u32 * ch + y) * w) + col as u32 * cw + x) as usize] = v;
                }
            }
        }
    }
    save_image(std::path::Path::new(out), w, ch * kinds.len() as u32, 1, &px, FileFormat::Png8).expect("save");
}
