//! Fast stroke preview: painting below an affine stack shows `A * x + B` from the cached layers
//! above, close to the exact composite, and settles to it bit for bit.

use std::sync::Arc;
use std::time::Duration;

use subcraft_compositor::{CompositeCache, EvalContext, composite_full};
use subcraft_core::{ChannelKind as C, ChannelValue, LayerId};
use subcraft_doc::{
    BlendMode, ChannelBlend, ContentEffect, ContentEffectKind, FillChannel, FillSource, Filter, Layer, LayerContent, ResourceStore,
    TextureSet,
};
use subcraft_materials::{MeshMaps, TextureSetGeometry};

const N: u32 = 256;
const BUDGET: Option<Duration> = Some(Duration::from_secs(60));

fn fill(ts: &TextureSet, name: &str, values: &[(C, [f32; 3], BlendMode, f32)]) -> Layer {
    let mut l = Layer::new_fill(name, ts);
    let LayerContent::Fill(f) = &mut l.content else { unreachable!() };
    f.channels.clear();
    l.blend.clear();
    for &(kind, v, mode, opacity) in values {
        f.channels.insert(kind, FillChannel::new(FillSource::uniform(ChannelValue(v))));
        l.blend.insert(kind, ChannelBlend { mode, opacity });
    }
    l
}

/// A patterned paint layer on Base Color, Roughness and Height.
fn paint(ts: &TextureSet, name: &str, seed: u32) -> Layer {
    let mut l = Layer::new_paint(name, ts);
    let LayerContent::Paint(p) = &mut l.content else { unreachable!() };
    for (i, kind) in [C::BaseColor, C::Roughness, C::Height].into_iter().enumerate() {
        let img = p.channel_mut(kind, N);
        for y in (seed * 13 % 50)..(seed * 13 % 50 + 90) {
            for x in (seed * 29 % 70)..(seed * 29 % 70 + 120) {
                let v = ((x * 7 + y * 3 + seed + i as u32) % 17) as f32 / 16.0;
                img.set(x, y, [v, 1.0 - v, 0.5 * v, 0.8]);
            }
        }
    }
    l
}

/// Whether texel `(x, y)` lies outside every dab (x from 30 to 90, y from 60 to 140).
fn untouched(x: u32, y: u32) -> bool {
    !(30..90).contains(&x) || !(60..140).contains(&y)
}

/// Bottom paint layer, then layers whose blends are affine in the backdrop, an isolated folder
/// with a blurred child (the stage graph path) and a passthrough folder.
fn stack(extra_on_top: Option<Layer>) -> (TextureSet, LayerId) {
    let mut ts = TextureSet::new("Stroke", 0, N);
    let bottom = ts.insert_above(None, paint(&ts, "P", 1));
    let half = fill(&ts, "Half", &[(C::BaseColor, [0.2, 0.6, 0.9], BlendMode::Normal, 0.5), (C::Roughness, [0.3; 3], BlendMode::Normal, 0.4)]);
    ts.insert_above(None, half);
    let mul = fill(&ts, "Mul", &[(C::BaseColor, [0.8, 0.5, 0.7], BlendMode::Multiply, 0.9), (C::Roughness, [0.6; 3], BlendMode::Screen, 0.7)]);
    ts.insert_above(None, mul);
    let add = fill(&ts, "Add", &[(C::Height, [0.25; 3], BlendMode::LinearDodge, 1.0)]);
    ts.insert_above(None, add);
    let folder = ts.insert_above(None, Layer::new_folder("Iso", &ts));
    let mut blurred = paint(&ts, "Blurred", 2);
    blurred.content_effects.push(Arc::new(ContentEffect::new(ContentEffectKind::Filter { channel: C::BaseColor, filter: Filter::Blur { radius: 6.0 } }, &ts)));
    ts.insert(Some(folder), 0, blurred).unwrap();
    let mut pass = Layer::new_folder("Pass", &ts);
    for kind in ts.channel_kinds().collect::<Vec<_>>() {
        pass.blend.insert(kind, ChannelBlend::new(BlendMode::Passthrough));
    }
    let pass = ts.insert_above(None, pass);
    let mut inner = paint(&ts, "Inner", 3);
    for b in inner.blend.values_mut() {
        b.opacity = 0.7;
    }
    ts.insert(Some(pass), 0, inner).unwrap();
    if let Some(l) = extra_on_top {
        ts.insert_above(None, l);
    }
    (ts, bottom)
}

fn dab(ts: &mut TextureSet, id: LayerId, x0: u32, value: f32) {
    let LayerContent::Paint(p) = &mut ts.find_mut(id).unwrap().content else { unreachable!() };
    for kind in [C::BaseColor, C::Roughness, C::Height] {
        let img = p.channel_mut(kind, N);
        for y in 60..140 {
            for x in x0..x0 + 40 {
                img.set(x, y, [value, 0.3, 1.0 - value, 1.0]);
            }
        }
    }
}

/// Channels whose layers above are affine in the backdrop in [`stack`] (Normal is combined by the
/// normal-map mode of the paint layers above).
const AFFINE: [C; 4] = [C::BaseColor, C::Height, C::Roughness, C::Metallic];

fn max_difference(a: &subcraft_compositor::Composite, b: &subcraft_compositor::Composite) -> f32 {
    max_difference_in(a, b, &AFFINE)
}

fn max_difference_in(a: &subcraft_compositor::Composite, b: &subcraft_compositor::Composite, kinds: &[C]) -> f32 {
    let mut worst = 0.0f32;
    for (kind, img) in a.channels.iter().filter(|(k, _)| kinds.contains(k)) {
        let other = &b.channels[kind];
        for y in 0..N {
            for x in 0..N {
                let (p, q) = (img.get(x, y), other.get(x, y));
                for c in 0..4 {
                    worst = worst.max((p[c] - q[c]).abs());
                }
            }
        }
    }
    worst
}

struct Fixture {
    geo: TextureSetGeometry,
    res: ResourceStore,
    maps: MeshMaps,
}

impl Fixture {
    fn new() -> Self {
        Self { geo: TextureSetGeometry::new(Arc::new(subcraft_mesh::primitives::plane(2.0, 1)), 0, N), res: ResourceStore::default(), maps: MeshMaps::new() }
    }
    fn ctx(&self) -> EvalContext<'_> {
        EvalContext { geometry: &self.geo, resources: &self.res, mesh_maps: &self.maps }
    }
}

#[test]
fn painting_below_an_affine_stack_previews_close_to_exact_and_settles_exactly() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (mut ts, bottom) = stack(None);
    let mut cache = CompositeCache::new();
    cache.update(&ts, &ctx);
    dab(&mut ts, bottom, 30, 0.9);
    let tiles = cache.update_within(&ts, &ctx, BUDGET);
    assert!(!tiles.is_empty());
    assert_eq!(cache.previewed_tiles(), tiles.len(), "every dirty tile previewed");
    let entries = cache.stroke_cache_len();
    assert!(entries > 0);
    let exact = composite_full(&ts, &ctx);
    let worst = max_difference(cache.composite().unwrap(), &exact);
    assert!(worst < 2e-3, "preview off by {worst}");

    // The next dab on the same tiles reuses the cached layers above.
    dab(&mut ts, bottom, 50, 0.1);
    cache.update_within(&ts, &ctx, BUDGET);
    assert_eq!(cache.stroke_cache_len(), entries, "no new suffix entries for the same tiles");
    let exact = composite_full(&ts, &ctx);
    assert!(max_difference(cache.composite().unwrap(), &exact) < 2e-3);

    // Right after an edit nothing settles; once edits pause, the previewed tiles become exact.
    assert!(cache.update_within(&ts, &ctx, BUDGET).is_empty());
    assert!(cache.previewed_tiles() > 0 && cache.has_pending() && !cache.has_work_now());
    std::thread::sleep(subcraft_compositor::cache::SETTLE);
    assert!(cache.has_work_now());
    cache.update_within(&ts, &ctx, BUDGET);
    assert_eq!(cache.previewed_tiles(), 0);
    assert!(!cache.has_pending());
    assert_eq!(cache.composite().unwrap(), &exact, "settled bit for bit");
}

#[test]
fn a_complete_update_settles_previewed_tiles_at_once() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (mut ts, bottom) = stack(None);
    let mut cache = CompositeCache::new();
    cache.update(&ts, &ctx);
    dab(&mut ts, bottom, 30, 0.9);
    cache.update_within(&ts, &ctx, BUDGET);
    assert!(cache.previewed_tiles() > 0);
    cache.update(&ts, &ctx);
    assert_eq!(cache.previewed_tiles(), 0);
    assert_eq!(cache.composite().unwrap(), &composite_full(&ts, &ctx));
}

#[test]
fn layers_that_are_not_affine_in_the_backdrop_are_evaluated_exactly() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let overlay = |ts: &TextureSet| fill(ts, "Overlay", &[(C::BaseColor, [0.7, 0.3, 0.6], BlendMode::Overlay, 1.0)]);
    let clamping_add = |ts: &TextureSet| fill(ts, "Dodge", &[(C::Roughness, [0.5; 3], BlendMode::LinearDodge, 1.0)]);
    let blur_on_stack = |ts: &TextureSet| {
        let mut l = Layer::new_paint("Filter", ts);
        for b in l.blend.values_mut() {
            b.mode = BlendMode::Passthrough;
        }
        l.content_effects.push(Arc::new(ContentEffect::new(ContentEffectKind::Filter { channel: C::Roughness, filter: Filter::Blur { radius: 4.0 } }, ts)));
        l
    };
    // (layer on top, channels it keeps out of the preview)
    let cases: [(&dyn Fn(&TextureSet) -> Layer, &[C]); 3] =
        [(&overlay, &[]), (&clamping_add, &[]), (&blur_on_stack, &[C::BaseColor, C::Height, C::Roughness, C::Metallic, C::Normal])];
    for (make, exact_kinds) in cases {
        let probe = TextureSet::new("Stroke", 0, N);
        let (mut ts, bottom) = stack(Some(make(&probe)));
        let mut cache = CompositeCache::new();
        cache.update(&ts, &ctx);
        dab(&mut ts, bottom, 30, 0.9);
        cache.update_within(&ts, &ctx, BUDGET);
        let exact = composite_full(&ts, &ctx);
        let shown = cache.composite().unwrap();
        for kind in exact_kinds {
            assert_eq!(shown.channels[kind], exact.channels[kind], "{kind:?} evaluated exactly");
        }
        // A secant preview leaves every texel the dab did not touch exactly as it was.
        for (kind, img) in &shown.channels {
            for y in 0..N {
                for x in (0..N).filter(|&x| untouched(x, y)) {
                    let (p, q) = (img.get(x, y), exact.channels[kind].get(x, y));
                    let worst = (0..4).map(|c| (p[c] - q[c]).abs()).fold(0.0, f32::max);
                    assert!(worst < 2e-3, "{kind:?} at ({x}, {y}): {p:?} vs {q:?}");
                }
            }
        }
        assert!(max_difference_in(shown, &exact, &[C::Height, C::Metallic]) < 2e-3);
        assert_eq!(cache.previewed_tiles() == 0, exact_kinds.len() == ts.channels.len(), "{exact_kinds:?}");
        cache.update(&ts, &ctx);
        assert_eq!(cache.composite().unwrap(), &exact);
    }
}

#[test]
fn a_secant_preview_follows_the_stroke_and_is_close_for_a_gentle_blend() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let probe = TextureSet::new("Stroke", 0, N);
    let soft = fill(&probe, "Soft", &[(C::Roughness, [0.55; 3], BlendMode::SoftLight, 0.6)]);
    let (mut ts, bottom) = stack(Some(soft));
    let mut cache = CompositeCache::new();
    cache.update(&ts, &ctx);
    for (x0, v) in [(30, 0.9), (40, 0.5), (50, 0.2)] {
        dab(&mut ts, bottom, x0, v);
        cache.update_within(&ts, &ctx, BUDGET);
        assert!(cache.previewed_tiles() > 0);
        let exact = composite_full(&ts, &ctx);
        let worst = max_difference_in(cache.composite().unwrap(), &exact, &[C::Roughness]);
        assert!(worst < 0.05, "soft light preview off by {worst}");
    }
    cache.update(&ts, &ctx);
    assert_eq!(cache.composite().unwrap(), &composite_full(&ts, &ctx));
}

#[test]
fn editing_a_layer_above_drops_the_cached_suffix() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (mut ts, bottom) = stack(None);
    let mut cache = CompositeCache::new();
    cache.update(&ts, &ctx);
    dab(&mut ts, bottom, 30, 0.9);
    cache.update_within(&ts, &ctx, BUDGET);
    assert!(cache.stroke_cache_len() > 0);
    // Change a layer above (its opacity), then paint below again: the old A and B must not be used.
    let id = ts.layers[1].id;
    ts.find_mut(id).unwrap().blend.get_mut(&C::BaseColor).unwrap().opacity = 0.9;
    cache.update(&ts, &ctx);
    dab(&mut ts, bottom, 50, 0.2);
    cache.update_within(&ts, &ctx, BUDGET);
    let exact = composite_full(&ts, &ctx);
    assert!(max_difference(cache.composite().unwrap(), &exact) < 2e-3);
    cache.update(&ts, &ctx);
    assert_eq!(cache.composite().unwrap(), &exact);
}
