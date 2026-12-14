//! Surface-constrained distance to convex creases. Exact on convex planar patches; conservative
//! vertex-graph paths across bends/non-convex patches. Never a UV dilation or a scene-space
//! nearest edge: disconnected objects and the back of a thin shell cannot short-circuit paths.
use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};
use glam::{Vec2, Vec3};
use subcraft_mesh::{Bvh, Mesh};

/// Curvature radius (fraction of the model's longest side) below which a smoothly shaded convex
/// surface counts as a rounded edge, so Spread grows from bevels too (a sphere or a gentle
/// cylinder stays a surface).
const ROUNDED_EDGE_RADIUS: f32 = 0.12;
/// Least total turn (radians) across a rounded band for it to count as an edge (about 17 degrees).
const MIN_ROUNDED_TURN: f32 = 0.3;
/// Cosine of the least turn (60 degrees) for an edge shaded smooth to count as a crease.
const SMOOTH_CREASE_COSINE: f32 = 0.5;

#[derive(Debug, Clone, Copy)]
struct Segment(Vec3, Vec3);

impl Segment {
    fn distance(self, p: Vec3) -> f32 {
        let ab = self.1 - self.0;
        let t = ((p - self.0).dot(ab) / ab.length_squared().max(1e-20)).clamp(0.0, 1.0);
        p.distance(self.0 + ab * t)
    }
}

struct Union(Vec<usize>);
impl Union {
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i { self.0[i] = self.0[self.0[i]]; i = self.0[i]; }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let a = self.root(a); let b = self.root(b); self.0[b] = a;
    }
}

#[derive(Clone, Copy)]
struct Visit(f32, usize);
impl PartialEq for Visit { fn eq(&self, o: &Self) -> bool { self.0.to_bits() == o.0.to_bits() && self.1 == o.1 } }
impl Eq for Visit {}
impl PartialOrd for Visit { fn partial_cmp(&self, o: &Self) -> Option<Ordering> { Some(self.cmp(o)) } }
impl Ord for Visit {
    fn cmp(&self, o: &Self) -> Ordering { o.0.total_cmp(&self.0).then_with(|| o.1.cmp(&self.1)) }
}

#[derive(Debug)]
struct Patch { segments: Vec<Segment>, convex: bool }

#[derive(Debug)]
pub struct SurfaceEdges {
    positions: Vec<Vec3>,
    triangles: Vec<[usize; 3]>,
    distance: Vec<f32>,
    patch: Vec<usize>,
    patches: Vec<Patch>,
    local: Vec<Vec<Segment>>,
    /// Surface distance of every node to the rounded-edge apex line.
    rounded: Vec<f32>,
}

impl SurfaceEdges {
    pub fn new(mesh: &Mesh) -> Self {
        let extent = mesh.bounds.extent().max_element().max(1e-12);
        let normalize = |p: Vec3| (p - mesh.bounds.min) / extent;
        // Bound seam tolerance by the smallest real edge so thin connected shells cannot
        // collapse. Neighbor buckets handle values landing on opposite quantization borders.
        let min_edge = (0..mesh.triangle_count()).flat_map(|t| {
            let p = mesh.tri_positions(t); [p[0].distance(p[1]), p[1].distance(p[2]), p[2].distance(p[0])]
        }).filter(|d| *d > 0.0).fold(f32::INFINITY, f32::min) / extent;
        let epsilon = (min_edge * 0.01).clamp(1e-12, 1e-6);
        let mut welded = HashMap::<(Option<u32>, [i64; 3]), Vec<usize>>::new();
        let mut positions: Vec<Vec3> = Vec::new();
        let mut node_normals: Vec<Vec3> = Vec::new();
        let mut triangles = Vec::with_capacity(mesh.triangle_count());
        // Face normals on the side the shading normals point to: a face wound the other way
        // (flipped faces) would otherwise read as a fold with its neighbours, a fake crease.
        let normals: Vec<Vec3> = (0..mesh.triangle_count()).map(|t| {
            let n = mesh.geometric_normal(t);
            let shading: Vec3 = mesh.tri(t).iter().filter_map(|&v| mesh.normals.get(v as usize)).sum();
            if n.dot(shading) < 0.0 { -n } else { n }
        }).collect();
        for (t, &normal) in normals.iter().enumerate() {
            let object = mesh.tri_object.get(t).copied().flatten();
            triangles.push(mesh.tri(t).map(|v| {
                let p = normalize(mesh.positions[v as usize]);
                let cell = p.to_array().map(|x| (x / epsilon).floor() as i64);
                let mut best = None; let mut nearest = epsilon * epsilon;
                for z in -1..=1 { for y in -1..=1 { for x in -1..=1 {
                    if let Some(nodes) = welded.get(&(object, [cell[0] + x, cell[1] + y, cell[2] + z])) {
                        for &node in nodes {
                            let distance = p.distance_squared(positions[node]);
                            if distance <= nearest && node_normals[node].dot(normal) > -0.999999
                                && (distance < nearest || best.is_none_or(|old| node < old)) {
                                nearest = distance; best = Some(node);
                            }
                        }
                    }
                } } }
                best.unwrap_or_else(|| {
                    let node = positions.len(); positions.push(p); node_normals.push(normal);
                    welded.entry((object, cell)).or_default().push(node); node
                })
            }));
        }
        // Whether the shading normals of triangles t and u agree at both ends (nodes a, b) of
        // their shared edge.
        let shaded = mesh.normals.len() == mesh.positions.len();
        let corner_normal = |nodes: &[usize; 3], t: usize, node: usize| nodes.iter().position(|&n| n == node).map(|k| mesh.normals[mesh.tri(t)[k] as usize]);
        let shaded_smooth = |tn: &[usize; 3], t: usize, un: &[usize; 3], u: usize, a: usize, b: usize| {
            shaded && [a, b].iter().all(|&node| match (corner_normal(tn, t, node), corner_normal(un, u, node)) {
                (Some(x), Some(y)) => x.dot(y) > 0.9999,
                _ => false,
            })
        };
        let centers: Vec<_> = triangles.iter().map(|v| (positions[v[0]] + positions[v[1]] + positions[v[2]]) / 3.0).collect();
        let mut incident = BTreeMap::<(usize, usize), Vec<usize>>::new();
        for (t, v) in triangles.iter().enumerate() {
            for k in 0..3 {
                let (a, b) = (v[k].min(v[(k + 1) % 3]), v[k].max(v[(k + 1) % 3]));
                incident.entry((a, b)).or_default().push(t);
            }
        }
        let buried = Buried::new(mesh);
        let to_mesh = |p: Vec3| mesh.bounds.min + p * extent;
        let mut union = Union((0..triangles.len()).collect());
        let mut sources = Vec::new();
        let mut adjacency = vec![Vec::new(); positions.len()];
        for (&(a, b), faces) in &incident {
            let length = positions[a].distance(positions[b]);
            adjacency[a].push((b, length)); adjacency[b].push((a, length));
            if let [t, u] = faces.as_slice() {
                let cosine = normals[*t].dot(normals[*u]);
                if cosine > 0.99999 { union.join(*t, *u); }
                // Ignore tessellation of smooth surfaces; retain actual convex creases >20°. An
                // edge the model shades smooth (one shading normal on both sides) is a facet of a
                // low-poly curve, not a worn edge, unless it turns sharply (above 60°).
                let smooth = shaded_smooth(&triangles[*t], *t, &triangles[*u], *u, a, b);
                let limit = if smooth { SMOOTH_CREASE_COSINE } else { 0.9396926 };
                if cosine < limit && (normals[*u] - normals[*t]).dot(centers[*u] - centers[*t]) > 1e-7 {
                    sources.push((a, b, *t, *u));
                }
            }
        }
        let patch: Vec<_> = (0..triangles.len()).map(|t| union.root(t)).collect();
        let mut patches: Vec<_> = (0..triangles.len()).map(|_| Patch { segments: Vec::new(), convex: false }).collect();
        let mut local = vec![Vec::new(); triangles.len()];
        let mut distance = vec![f32::INFINITY; positions.len()];
        let mut queue = BinaryHeap::new();
        for (a, b, t, u) in sources {
            // Only exposed crease spans are wear sources. Spans buried inside another part
            // (e.g. a box edge inside an overlapping post) must not start wear on visible faces.
            for segment in buried.as_ref().map_or_else(|| vec![Segment(positions[a], positions[b])],
                |buried| buried.exposed(Segment(positions[a], positions[b]), t, to_mesh)) {
                for face in [t, u] { patches[patch[face]].segments.push(segment); local[face].push(segment); }
                for node in [a, b] {
                    let d = segment.distance(positions[node]);
                    if d < distance[node] { distance[node] = d; queue.push(Visit(d, node)); }
                }
            }
        }
        // Rounded edges: nodes whose shading normal turns faster than ROUNDED_EDGE_RADIUS (convex
        // only), as distance sources a little behind a crease.
        // The fastest turn of the shading normals over a node's edges (across a bevel, not along
        // it), from each triangle's own corner normals: hard edges, whose corners carry split
        // normals, never count (they are creases above when sharp enough).
        let mut bend = vec![0.0f32; positions.len()];
        if mesh.normals.len() == mesh.positions.len() {
            for (t, nodes) in triangles.iter().enumerate() {
                let corners = mesh.tri(t).map(|v| mesh.normals[v as usize]);
                for k in 0..3 {
                    let (i, j) = (k, (k + 1) % 3);
                    let d = positions[nodes[i]] - positions[nodes[j]];
                    let turn = (corners[i] - corners[j]).dot(d) / d.length_squared().max(1e-20);
                    if turn.is_finite() {
                        for node in [nodes[i], nodes[j]] { bend[node] = bend[node].max(turn); }
                    }
                }
            }
        }
        // Rounded edges: the band of nodes whose shading turns faster than ROUNDED_EDGE_RADIUS. Its
        // own line is its apex, so low wear is a thin line there and more wear widens it across
        // the band and beyond: every band node starts behind the apex by how much gentler it
        // turns than the sharpest turn nearby (or, on an even bevel, by how far it is from the
        // band's middle), and other nodes by their surface distance to the band.
        let threshold = 1.0 / ROUNDED_EDGE_RADIUS;
        let n = positions.len();
        let mut band: Vec<bool> = bend.iter().map(|&k| k > threshold).collect();
        // Surface distance of every band node to the band border, and the widest such inset
        // nearby (the band's half width there).
        let extent_of = |band: &[bool]| -> (Vec<f32>, Vec<f32>) {
            let mut inset = vec![f32::INFINITY; n];
            let mut heap = BinaryHeap::new();
            for v in 0..n {
                if band[v] && adjacency[v].iter().any(|&(u, _)| !band[u]) { inset[v] = 0.0; heap.push(Visit(0.0, v)); }
            }
            while let Some(Visit(d, v)) = heap.pop() {
                if d > inset[v] { continue; }
                for &(u, length) in &adjacency[v] {
                    if band[u] && d + length < inset[u] { inset[u] = d + length; heap.push(Visit(d + length, u)); }
                }
            }
            let inset: Vec<f32> = inset.iter().zip(band).map(|(&d, &b)| if b && !d.is_finite() { 0.0 } else { d }).collect();
            let mut half = inset.clone();
            for _ in 0..6 {
                half = (0..n).map(|v| if !band[v] { half[v] } else {
                    adjacency[v].iter().filter(|&&(u, _)| band[u]).fold(half[v], |acc, &(u, _)| acc.max(half[u]))
                }).collect();
            }
            (inset, half)
        };
        // A bevel turns the surface through a real angle across its width. A tessellation
        // hiccup (e.g. where a sphere's pole fan meets its rings) turns fast over one short edge
        // but only by a degree or two in total: not an edge.
        {
            let (_, half) = extent_of(&band);
            let mut total = vec![0.0f32; n];
            for v in 0..n {
                if band[v] {
                    let edge = adjacency[v].iter().map(|&(_, l)| l).sum::<f32>() / adjacency[v].len().max(1) as f32;
                    total[v] = bend[v] * (2.0 * half[v] + edge);
                }
            }
            for _ in 0..6 {
                total = (0..n).map(|v| if !band[v] { 0.0 } else {
                    adjacency[v].iter().filter(|&&(u, _)| band[u]).fold(total[v], |acc, &(u, _)| acc.max(total[u]))
                }).collect();
            }
            for v in 0..n { band[v] = band[v] && total[v] > MIN_ROUNDED_TURN; }
        }
        let band = band;
        let band_ring = |values: &[f32], pick: fn(f32, f32) -> f32| -> Vec<f32> {
            (0..n).map(|v| if !band[v] { values[v] } else {
                adjacency[v].iter().filter(|&&(u, _)| band[u]).fold(values[v], |acc, &(u, _)| pick(acc, values[u]))
            }).collect()
        };
        // Tessellation makes the turn uneven along a rim: smooth it over the band first.
        let mut turn = bend.clone();
        for _ in 0..3 {
            turn = (0..n).map(|v| if !band[v] { turn[v] } else {
                let (sum, count) = adjacency[v].iter().filter(|&&(u, _)| band[u]).fold((turn[v], 1.0f32), |(s, c), &(u, _)| (s + turn[u], c + 1.0));
                sum / count
            }).collect();
        }
        let (inset, _) = extent_of(&band);
        let (mut sharp, mut soft, mut half) = (turn.clone(), turn.clone(), inset.clone());
        for _ in 0..6 {
            sharp = band_ring(&sharp, f32::max);
            soft = band_ring(&soft, f32::min);
            half = band_ring(&half, f32::max);
        }
        let mut rounded = vec![f32::INFINITY; n];
        let mut heap = BinaryHeap::new();
        for v in 0..n {
            if band[v] {
                let gentler = half[v] * (1.0 - turn[v] / sharp[v].max(1e-6)).clamp(0.0, 1.0) * 2.0;
                let off_middle = (half[v] - inset[v]).max(0.0);
                let varies = (3.0 * (1.0 - soft[v] / sharp[v].max(1e-6))).clamp(0.0, 1.0);
                rounded[v] = off_middle + (gentler.min(half[v]) - off_middle) * varies;
                heap.push(Visit(rounded[v], v));
            }
        }
        while let Some(Visit(d, v)) = heap.pop() {
            if d > rounded[v] { continue; }
            for &(u, length) in &adjacency[v] {
                if !band[u] && d + length < rounded[u] { rounded[u] = d + length; heap.push(Visit(d + length, u)); }
            }
        }
        let mut patch_points = vec![Vec::new(); triangles.len()];
        let mut patch_area = vec![0.0; triangles.len()];
        for (t, v) in triangles.iter().enumerate() {
            let [a, b, c] = v.map(|i| positions[i]);
            let (x, y) = normals[patch[t]].any_orthonormal_pair();
            patch_points[patch[t]].extend([a, b, c].map(|p| Vec2::new(p.dot(x), p.dot(y))));
            patch_area[patch[t]] += (b - a).cross(c - a).length() * 0.5;
        }
        for i in 0..patches.len() {
            if !patches[i].segments.is_empty() {
                let hull = hull_area(&mut patch_points[i]);
                patches[i].convex = (hull - patch_area[i]).abs() < hull.max(1e-12) * 1e-4;
            }
        }
        while let Some(Visit(d, node)) = queue.pop() {
            if d > distance[node] { continue; }
            for &(next, length) in &adjacency[node] {
                let candidate = d + length;
                if candidate < distance[next] { distance[next] = candidate; queue.push(Visit(candidate, next)); }
            }
        }
        Self { positions, triangles, distance, patch, patches, local, rounded }
    }

    /// Position must use the mesh's normalized object-space frame, matching TileGeometry.
    pub fn distance(&self, triangle: usize, point: Vec3) -> f32 {
        let patch = &self.patches[self.patch[triangle]];
        let mut d = f32::INFINITY;
        // A straight segment stays on a convex planar patch. Otherwise use only this triangle
        // and actual graph paths, avoiding shortcuts across holes/concave silhouettes.
        let sources = if patch.convex { &patch.segments } else { &self.local[triangle] };
        for &segment in sources { d = d.min(segment.distance(point)); }
        for &v in &self.triangles[triangle] { d = d.min(point.distance(self.positions[v]) + self.distance[v]); }
        d
    }

    /// Surface distance to the apex line of the nearest rounded (bevelled) edge: linear across
    /// each triangle, so the line is continuous.
    pub fn rounded_distance(&self, triangle: usize, point: Vec3) -> f32 {
        let nodes = self.triangles[triangle];
        let start = nodes.map(|v| self.rounded[v]);
        if start.iter().all(|s| !s.is_finite()) { return f32::INFINITY; }
        let [a, b, c] = nodes.map(|v| self.positions[v]);
        let mut d = nodes.iter().map(|&v| point.distance(self.positions[v]) + self.rounded[v]).fold(f32::INFINITY, f32::min);
        if start.iter().all(|s| s.is_finite()) {
            let (e0, e1, ep) = (b - a, c - a, point - a);
            let (d00, d01, d11) = (e0.dot(e0), e0.dot(e1), e1.dot(e1));
            let (d20, d21) = (ep.dot(e0), ep.dot(e1));
            let den = d00 * d11 - d01 * d01;
            if den.abs() > 1e-24 {
                let v = ((d11 * d20 - d01 * d21) / den).clamp(0.0, 1.0);
                let w = ((d00 * d21 - d01 * d20) / den).clamp(0.0, 1.0 - v);
                d = d.min(start[0] * (1.0 - v - w) + start[1] * v + start[2] * w);
            }
        }
        d
    }
}

/// Inside test against the other separate parts of a mesh (objects/connected elements).
struct Buried { bvh: Bvh, group: Vec<usize>, bounds: Vec<(Vec3, Vec3)> }

impl Buried {
    /// `None` for a single part: nothing can bury its edges, so skip all ray work.
    fn new(mesh: &Mesh) -> Option<Self> {
        let elements = subcraft_mesh::topology::mesh_elements(mesh);
        let mut ids = HashMap::new();
        let mut bounds: Vec<(Vec3, Vec3)> = Vec::new();
        let group = (0..mesh.triangle_count()).map(|t| {
            let next = ids.len();
            let g = *ids.entry((elements[t], mesh.tri_object.get(t).copied().flatten())).or_insert(next);
            if g == bounds.len() { bounds.push((Vec3::INFINITY, Vec3::NEG_INFINITY)); }
            for p in mesh.tri_positions(t) { bounds[g] = (bounds[g].0.min(p), bounds[g].1.max(p)); }
            g
        }).collect();
        (bounds.len() > 1).then(|| Self { bvh: Bvh::build(mesh), group, bounds })
    }

    /// Inside one other part when every probe ray first meets that part's back side. Parts are
    /// tested separately: overlapping solids (a band passing through a post) must not hide each
    /// other's walls. Open sheets and coplanar contacts let a ray escape, so they stay exposed.
    fn inside(&self, p: Vec3, triangle: usize) -> bool {
        const PROBES: [Vec3; 6] = [Vec3::new(1.0, 0.013, 0.007), Vec3::new(-1.0, 0.011, -0.017), Vec3::new(0.019, 1.0, 0.005),
            Vec3::new(-0.007, -1.0, 0.013), Vec3::new(0.005, -0.017, 1.0), Vec3::new(0.011, 0.007, -1.0)];
        let own = self.group[triangle];
        self.bounds.iter().enumerate().any(|(g, &(min, max))| g != own && p.cmpge(min).all() && p.cmple(max).all()
            && PROBES.iter().all(|d| self.bvh.intersect_filtered(p, d.normalize(), 0.0, f32::INFINITY, |t| self.group[t as usize] == g)
                .is_some_and(|hit| !hit.front_face)))
    }

    /// Exposed spans of a crease segment (normalized frame), tested at <=1% of the extent.
    fn exposed(&self, segment: Segment, triangle: usize, to_mesh: impl Fn(Vec3) -> Vec3) -> Vec<Segment> {
        let pieces = (segment.0.distance(segment.1) / 0.01).ceil().clamp(1.0, 16.0) as usize;
        let at = |i: usize| segment.0.lerp(segment.1, i as f32 / pieces as f32);
        let mut out: Vec<Segment> = Vec::new();
        let (mut open, mut all) = (false, true);
        for i in 0..pieces {
            if self.inside(to_mesh((at(i) + at(i + 1)) * 0.5), triangle) { open = false; all = false; continue; }
            match out.last_mut() { Some(last) if open => last.1 = at(i + 1), _ => out.push(Segment(at(i), at(i + 1))) }
            open = true;
        }
        // Fully exposed creases keep their exact endpoints (exact planar distances).
        if all { vec![segment] } else { out }
    }
}

fn hull_area(points: &mut Vec<Vec2>) -> f32 {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 { return 0.0; }
    let mut hull: Vec<Vec2> = Vec::new();
    for &p in points.iter() {
        while hull.len() >= 2 && (hull[hull.len() - 1] - hull[hull.len() - 2]).perp_dot(p - hull[hull.len() - 1]) <= 0.0 { hull.pop(); }
        hull.push(p);
    }
    let lower = hull.len();
    for &p in points.iter().rev().skip(1) {
        while hull.len() > lower && (hull[hull.len() - 1] - hull[hull.len() - 2]).perp_dot(p - hull[hull.len() - 1]) <= 0.0 { hull.pop(); }
        hull.push(p);
    }
    hull.windows(2).map(|p| p[0].perp_dot(p[1])).sum::<f32>().abs() * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use subcraft_mesh::{Corner, MeshBuilder, primitives};

    #[test]
    fn convex_planar_patch_distances_are_exact_across_subdivisions_and_uv_seams() {
        for subdivisions in [1, 4, 13] {
            let mesh = primitives::atlas_box(Vec3::splat(2.0), subdivisions, "Distance golden");
            let field = SurfaceEdges::new(&mesh);
            for t in 0..mesh.triangle_count() {
                let [a, b, c] = mesh.tri_positions(t);
                for bary in [[0.2, 0.3, 0.5], [1.0, 0.0, 0.0], [0.0, 0.5, 0.5]] {
                    let p = a * bary[0] + b * bary[1] + c * bary[2];
                    let normal = mesh.geometric_normal(t).abs();
                    let expected = [0, 1, 2].into_iter().filter(|&axis| normal[axis] < 0.5)
                        .map(|axis| (1.0 - p[axis].abs()) * 0.5).fold(f32::INFINITY, f32::min);
                    let got = field.distance(t, (p + Vec3::ONE) * 0.5);
                    assert!((got - expected).abs() < 2e-6, "subdivision {subdivisions}, triangle {t}, {p:?}: {got} != {expected}");
                }
            }
        }
    }

    #[test]
    fn thin_surfaces_and_disconnected_coincident_objects_do_not_leak_sources() {
        let slab = primitives::thin_slab(2.0, 2.0, 0.0002);
        let field = SurfaceEdges::new(&slab);
        for t in 0..slab.triangle_count() {
            if slab.geometric_normal(t).z > 0.99 {
                let [a, b, c] = slab.tri_positions(t);
                let p = (a + b + c) / 3.0;
                let expected = (1.0 - p.x.abs().max(p.y.abs())) * 0.5;
                assert!((field.distance(t, (p - slab.bounds.min) / 2.0) - expected).abs() < 2e-6);
            }
        }
        let mut builder = MeshBuilder::new("Coincident separate objects"); let material = builder.material("M");
        let mut plane_start = 0;
        for (name, source) in [("Cube", primitives::cube(2.0)), ("Plane", primitives::plane(2.0, 2))] {
            builder.object(name);
            if name == "Plane" { plane_start = builder.triangle_count(); }
            for t in 0..source.triangle_count() {
                let p = source.tri_positions(t); let uv = source.tri_uvs(t);
                builder.push_triangle(material, [0, 1, 2].map(|i| Corner { position: p[i], uv: Some(uv[i]), normal: Some(source.geometric_normal(t)) }));
            }
        }
        let mesh = builder.build().unwrap(); let field = SurfaceEdges::new(&mesh);
        for t in plane_start..mesh.triangle_count() {
            let [a, b, c] = mesh.tri_positions(t);
            assert!(field.distance(t, ((a + b + c) / 3.0 + Vec3::ONE) * 0.5).is_infinite());
        }
    }

    /// Low-poly prism: `sides` flat facets shaded smooth (radial normals) and hard caps, or a box
    /// with every corner shaded smooth (`sides` = 4, `box_corners`).
    fn smooth_prism(sides: u32, box_corners: bool) -> Mesh {
        let mut b = MeshBuilder::new("Low poly"); let m = b.material("M");
        let ring = |i: u32, y: f32| { let a = std::f32::consts::TAU * (i as f32 + 0.5) / sides as f32; Vec3::new(a.cos(), y, a.sin()) };
        let shade = |p: Vec3| if box_corners { p.normalize() } else { Vec3::new(p.x, 0.0, p.z).normalize() };
        let uv = Some(Vec2::ZERO);
        let mut tri = |c: [Vec3; 3], n: [Vec3; 3]| { b.push_triangle(m, [0, 1, 2].map(|k| Corner { position: c[k], normal: Some(n[k]), uv })); };
        for i in 0..sides {
            let q = [ring(i, -1.0), ring(i + 1, -1.0), ring(i + 1, 1.0), ring(i, 1.0)];
            tri([q[0], q[2], q[1]], [q[0], q[2], q[1]].map(shade));
            tri([q[0], q[3], q[2]], [q[0], q[3], q[2]].map(shade));
            for y in [-1.0f32, 1.0] {
                let c = [Vec3::new(0.0, y, 0.0), ring(i, y), ring(i + 1, y)];
                let n = if box_corners { c.map(|p| if p.x == 0.0 { Vec3::Y * y } else { p.normalize() }) } else { [Vec3::Y * y; 3] };
                if y > 0.0 { tri([c[0], c[2], c[1]], [n[0], n[2], n[1]]); } else { tri(c, n); }
            }
        }
        b.build().unwrap()
    }

    #[test]
    fn smooth_shaded_low_poly_facets_are_not_worn_edges() {
        // A 10-sided low-poly cylinder: each side edge turns 36 degrees but is shaded smooth, so
        // only the hard cap rims wear (the facet edges used to get a line each).
        let mesh = smooth_prism(10, false);
        let field = SurfaceEdges::new(&mesh);
        let extent = mesh.bounds.extent().max_element();
        let mut checked = 0;
        for t in 0..mesh.triangle_count() {
            if mesh.geometric_normal(t).y.abs() > 0.5 { continue; }
            let [a, b, c] = mesh.tri_positions(t);
            // On the side face, beside its edge with the next facet, half way up.
            let mut p = (a + b + c) / 3.0;
            p.y = 0.0;
            let got = field.distance(t, (p - mesh.bounds.min) / extent);
            assert!(got > 0.9 / extent, "facet edge counted as a worn edge: {got}");
            checked += 1;
        }
        assert!(checked >= 10);
        // A box shaded smooth all over still wears on its 90 degree edges.
        let cube = smooth_prism(4, true);
        let field = SurfaceEdges::new(&cube);
        let extent = cube.bounds.extent().max_element();
        let side = (0..cube.triangle_count()).find(|&t| cube.geometric_normal(t).y.abs() < 0.5).unwrap();
        let [a, b, c] = cube.tri_positions(side);
        let p = (a + b + c) / 3.0;
        let along = Vec3::new(p.x, -0.95, p.z);
        let got = field.distance(side, (along - cube.bounds.min) / extent);
        assert!(got < 0.1 / extent, "90 degree smooth edge lost: {got}");
    }

    #[test]
    fn flipped_faces_are_not_folds_and_flat_shading_keeps_hard_edges() {
        let distances = |mesh: &Mesh| -> Vec<f32> {
            let field = SurfaceEdges::new(mesh);
            let extent = mesh.bounds.extent().max_element();
            (0..mesh.triangle_count()).map(|t| {
                let [a, b, c] = mesh.tri_positions(t);
                field.distance(t, ((a + b + c) / 3.0 - mesh.bounds.min) / extent)
            }).collect()
        };
        // Smooth shaded low poly sphere with every third face wound against its shading normals
        // (flipped faces from another tool): still one curved surface, no creases.
        let mut flipped = primitives::uv_sphere(1.0, 12, 8);
        for t in (0..flipped.triangle_count()).step_by(3) { flipped.indices.swap(3 * t + 1, 3 * t + 2); }
        assert!(distances(&flipped).iter().all(|d| d.is_infinite()), "flipped faces became creases");
        // The same sphere flat shaded (split normals on every edge): its edges are hard.
        let sphere = primitives::uv_sphere(1.0, 12, 8);
        let mut builder = MeshBuilder::new("Flat sphere"); let material = builder.material("M");
        for t in 0..sphere.triangle_count() {
            let p = sphere.tri_positions(t); let uv = sphere.tri_uvs(t);
            builder.push_triangle(material, [0, 1, 2].map(|i| Corner { position: p[i], uv: Some(uv[i]), normal: Some(sphere.geometric_normal(t)) }));
        }
        assert!(distances(&builder.build().unwrap()).iter().all(|d| d.is_finite() && *d < 0.2), "flat shaded facets lost their edges");
    }

    #[test]
    fn crease_spans_buried_inside_other_parts_are_not_wear_sources() {
        // Default crate: the body's vertical edges lie entirely inside the corner posts, and the
        // ends of its top edges run into them. Only exposed spans may start wear.
        let mesh = primitives::sample_crate();
        let field = SurfaceEdges::new(&mesh);
        let extent = mesh.bounds.extent().max_element();
        let body = mesh.objects.iter().position(|o| o.name == "Body").unwrap() as u32;
        let mut checked = 0;
        for t in 0..mesh.triangle_count() {
            if mesh.tri_object[t] != Some(body) { continue; }
            let [a, b, c] = mesh.tri_positions(t);
            for bary in [[0.2, 0.3, 0.5], [0.6, 0.2, 0.2], [1.0 / 3.0; 3]] {
                let p = a * bary[0] + b * bary[1] + c * bary[2];
                let n = mesh.geometric_normal(t);
                // Body side faces (normal ±X or ±Z): nearest exposed crease is the top/bottom rim.
                if n.y.abs() > 0.5 { continue; }
                let expected = (0.5 - p.y.abs()) / extent;
                let got = field.distance(t, (p - mesh.bounds.min) / extent);
                assert!(got >= expected - 1e-4, "{p:?}: buried vertical edge leaks wear ({got} < {expected})");
                assert!(got <= expected + 0.2 / extent, "{p:?}: exposed rim lost ({got} vs {expected})");
                checked += 1;
            }
        }
        assert!(checked > 50);
    }

    #[test]
    fn hull_test_rejects_concave_patches_and_holes() {
        let mut points = vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y, Vec2::splat(0.5)];
        assert!((hull_area(&mut points) - 1.0).abs() < 1e-6);
        // Area missing from the convex hull (a cutout or a hole) must reject direct shortcuts.
        assert!((hull_area(&mut points) - 0.75).abs() > 0.01);
    }
}
