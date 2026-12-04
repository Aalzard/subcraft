//! Fast preview of an edit below other layers (painting on a low layer of a big stack).
//!
//! A brush dab on top-level layer `k` changes the accumulation `x` after `k`; the composite is
//! then every layer above applied to `x`. When each of those layers acts on the texel below it
//! as an affine function (a Normal, Multiply or Screen blend, a Replace, an add on a signed
//! channel, a passthrough folder of such layers) the whole suffix is, per texel and component,
//! `out = A * x + B`, with `A` and `B` independent of what is painted below. They are found once
//! per tile by evaluating the layers above on two uniform backdrops (0 and 1), and stay valid as
//! long as the layers above are the same (`Arc` identity), across dabs and strokes. A dab then
//! only evaluates the layers up to `k` and one multiply-add per texel.
//!
//! The preview equals the exact composite up to rounding (the backdrop goes through the same
//! arithmetic in another order). Interactive updates use it; the tiles it produced are evaluated
//! exactly once edits pause ([`crate::CompositeCache`]), so the composite still converges bit for
//! bit to a full evaluation.
//!
//! Not used when a layer above reads its surroundings or other channels: neighborhood filters on
//! the stack (a filter in Passthrough), any blend that is not affine in the backdrop (Overlay,
//! Darken, HSV, normal-map combine, a clamping add), anchors, Compare Masks, micro details,
//! material filters reading across channels, or a transparent texture set.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;
use subcraft_core::{ChannelKind, ChannelValue};
use subcraft_doc::{BlendMode, ChannelBlend, FillChannel, FillSource, Layer, LayerContent, TextureSet};
use subcraft_image::TILE_TEXELS;

use crate::blend::BlendTarget;
use crate::prefix::{ContentCache, Packed};
use crate::{ChangedTiles, Composite, EvalContext};

/// Bytes the cached suffixes may hold.
const BUDGET: usize = 256 << 20;

/// `out = a * x + b` per texel and component (alpha: `b`).
struct Affine {
    a: Packed,
    b: Packed,
}

/// The layers above an edited layer as an affine function, per channel and tile.
#[derive(Default)]
pub(crate) struct Suffix {
    /// The layers above the edited one (identity), what the entries belong to.
    above: Vec<Arc<Layer>>,
    resolution: u32,
    /// `None`: the tile's channel is not affine in practice (exact evaluation).
    entries: HashMap<(ChannelKind, usize), (Option<Arc<Affine>>, u64)>,
    /// Non-affine channels: the accumulation after the edited layer behind what the composite
    /// shows (the secant preview moves from there).
    before: HashMap<(ChannelKind, usize), Arc<Packed>>,
    bytes: usize,
    clock: u64,
}

impl Suffix {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    fn sync(&mut self, above: &[Arc<Layer>], resolution: u32) {
        let same = self.resolution == resolution && self.above.len() == above.len() && self.above.iter().zip(above).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            self.clear();
            self.above = above.to_vec();
            self.resolution = resolution;
        }
    }

    /// A tile was evaluated exactly: what it shows no longer follows a recorded backdrop.
    pub(crate) fn forget(&mut self, t: usize) {
        if !self.before.is_empty() {
            for kind in ChannelKind::ALL {
                self.before.remove(&(kind, t));
            }
        }
    }

    fn insert(&mut self, key: (ChannelKind, usize), value: Option<Arc<Affine>>) {
        self.clock += 1;
        self.bytes += value.as_ref().map_or(16, |v| v.a.bytes() + v.b.bytes());
        if let Some((old, _)) = self.entries.insert(key, (value, self.clock)) {
            self.bytes -= old.as_ref().map_or(16, |v| v.a.bytes() + v.b.bytes());
        }
        if self.bytes > BUDGET {
            // Drop the least recently used quarter.
            let mut stamps: Vec<u64> = self.entries.values().map(|e| e.1).collect();
            stamps.sort_unstable();
            let cut = stamps[stamps.len() / 4];
            let bytes = &mut self.bytes;
            self.entries.retain(|_, (v, stamp)| {
                let keep = *stamp > cut;
                if !keep {
                    *bytes -= v.as_ref().map_or(16, |v| v.a.bytes() + v.b.bytes());
                }
                keep
            });
        }
    }

    fn get(&mut self, key: (ChannelKind, usize)) -> Option<Option<Arc<Affine>>> {
        self.clock += 1;
        let clock = self.clock;
        self.entries.get_mut(&key).map(|e| {
            e.1 = clock;
            e.0.clone()
        })
    }

    /// Cached entries (for tests).
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Whether `mode` on channel `target` is affine in the backdrop value (with an opaque backdrop
/// the composite is `lerp(cb, B(cb, cs), a)`), with no clamp in the usual value range.
fn affine_mode(mode: BlendMode, target: BlendTarget) -> bool {
    match mode {
        BlendMode::Normal | BlendMode::Replace | BlendMode::Disable => true,
        BlendMode::NormalMapCombine | BlendMode::NormalMapDetail | BlendMode::NormalMapInverseDetail => !target.normal,
        BlendMode::Multiply | BlendMode::Screen => !target.normal,
        BlendMode::LinearDodge | BlendMode::Subtract | BlendMode::InverseSubtract | BlendMode::SignedAddition => target.signed && !target.normal,
        _ => false,
    }
}

/// How the layers above an edited one can be previewed in a channel (ordered: worst first).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Class {
    /// A layer reads neighbouring texels or whole-texture statistics of the stack: exact only.
    Exact,
    /// Per texel but not affine (Overlay, Darken, normal-map combine...): previewed by a secant
    /// from the current composite, `s + A * (x - x_before)`.
    Local,
    /// Per texel and affine: `A * x + B`, equal to the exact result up to rounding.
    Affine,
}

/// How layer `l` acts on the accumulation below it in channel `kind`.
fn class_over(l: &Layer, kind: ChannelKind) -> Class {
    if !l.visible {
        return Class::Affine;
    }
    let blend = l.blend_for(kind);
    if !blend.is_active() {
        return Class::Affine;
    }
    if blend.mode == BlendMode::Passthrough {
        // Its effects process the stack below; without any it passes it through (a folder's
        // children then act on it directly).
        if l.content_effects.iter().any(|e| e.visible) {
            return Class::Exact;
        }
        return l.children().iter().map(|c| class_over(c, kind)).min().unwrap_or(Class::Affine);
    }
    // An isolated folder or a layer: its content does not depend on the stack below.
    if affine_mode(blend.mode, BlendTarget::for_channel(kind)) { Class::Affine } else { Class::Local }
}

/// What an edit since `old` changed: top-level layer `k`, and per channel of the texture set how
/// the layers above it can be previewed.
pub(crate) struct Edit {
    pub(crate) k: usize,
    pub(crate) classes: Vec<(ChannelKind, Class)>,
}

/// The edit since `old` when the composite of `ts` can be previewed through the suffix above the
/// edited layer (`None`: evaluate exactly).
pub(crate) fn edited_below(old: &[Arc<Layer>], ts: &TextureSet) -> Option<Edit> {
    let new = &ts.layers;
    if ts.transparent || old.len() != new.len() {
        return None;
    }
    let mut changed = old.iter().zip(new).enumerate().filter(|(_, (a, b))| !Arc::ptr_eq(a, b)).map(|(i, _)| i);
    let k = changed.next()?;
    if changed.next().is_some() || k + 1 >= new.len() {
        return None;
    }
    if subcraft_doc::anchor::has_references(new)
        || crate::stages::has_compare(new)
        || crate::stages::has_micro_details(new)
        || crate::material::reads_across(new)
    {
        return None;
    }
    let classes: Vec<(ChannelKind, Class)> =
        ts.channel_kinds().map(|kind| (kind, new[k + 1..].iter().map(|l| class_over(l, kind)).min().unwrap_or(Class::Affine))).collect();
    classes.iter().any(|c| c.1 != Class::Exact).then_some(Edit { k, classes })
}

/// A uniform layer replacing the accumulation with `v` in every channel.
fn probe_layer(ts: &TextureSet, v: f32) -> Arc<Layer> {
    let mut l = Layer::new_fill("probe", ts);
    if let LayerContent::Fill(fill) = &mut l.content {
        for kind in ts.channel_kinds() {
            fill.channels.insert(kind, FillChannel::new(FillSource::uniform(ChannelValue([v; 3]))));
        }
    }
    for kind in ts.channel_kinds() {
        l.blend.insert(kind, ChannelBlend::new(BlendMode::Replace));
    }
    Arc::new(l)
}

/// `ts` with other layers, evaluated for `kinds` only.
fn with_layers(ts: &TextureSet, layers: Vec<Arc<Layer>>, kinds: &[ChannelKind]) -> TextureSet {
    let mut out = ts.clone();
    out.layers = layers;
    out.channels.retain(|c| kinds.contains(&c.kind));
    out
}

/// Preview `tiles` of `ts` (`edit`, see [`edited_below`]; `old` the layers the composite shows)
/// into `composite`: the previewable channels through the cached suffix, the others exactly.
/// Returns the changed tiles per channel and the tiles that need an exact evaluation instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn preview(
    composite: &mut Composite,
    ts: &TextureSet,
    old: &[Arc<Layer>],
    ctx: &EvalContext,
    edit: &Edit,
    tiles: &[usize],
    suffix: &mut Suffix,
    content: &ContentCache,
) -> (ChangedTiles, Vec<usize>) {
    let k = edit.k;
    suffix.sync(&ts.layers[k + 1..], ts.resolution);
    let kinds: Vec<ChannelKind> = edit.classes.iter().filter(|c| c.1 != Class::Exact).map(|c| c.0).collect();
    let local: Vec<ChannelKind> = edit.classes.iter().filter(|c| c.1 == Class::Local).map(|c| c.0).collect();
    let rest: Vec<ChannelKind> = edit.classes.iter().filter(|c| c.1 == Class::Exact).map(|c| c.0).collect();
    // The layers above as A and B, for the tiles that have none yet.
    let missing: Vec<usize> = tiles.iter().copied().filter(|&t| kinds.iter().any(|&kind| !suffix.entries.contains_key(&(kind, t)))).collect();
    if !missing.is_empty() {
        let probes = [probe_layer(ts, 0.0), probe_layer(ts, 1.0)];
        // What the probes actually hold per channel (a fill may encode its value).
        let backdrop: Vec<HashMap<ChannelKind, [f32; 4]>> = probes
            .iter()
            .map(|p| {
                let only = with_layers(ts, vec![p.clone()], &kinds);
                crate::evaluate_pixels(&only, ctx, &missing[..1], None)
                    .into_iter()
                    .flat_map(|(_, px)| px.into_iter().map(|(kind, px)| (kind, px[0])))
                    .collect()
            })
            .collect();
        let runs: Vec<HashMap<usize, crate::TilePixels>> = probes
            .iter()
            .map(|p| {
                let mut layers = vec![p.clone()];
                layers.extend(ts.layers[k + 1..].iter().cloned());
                crate::evaluate_pixels(&with_layers(ts, layers, &kinds), ctx, &missing, Some(content)).into_iter().collect()
            })
            .collect();
        let fitted: Vec<((ChannelKind, usize), Option<Arc<Affine>>)> = missing
            .par_iter()
            .flat_map_iter(|&t| {
                let (s0, s1) = (&runs[0][&t], &runs[1][&t]);
                let backdrop = &backdrop;
                s0.iter().filter_map(move |(kind, p0)| {
                    let p1 = &s1.iter().find(|(k1, _)| k1 == kind)?.1;
                    let (x0, x1) = (backdrop[0].get(kind)?, backdrop[1].get(kind)?);
                    Some(((*kind, t), fit(p0, p1, x0, x1).map(Arc::new)))
                })
            })
            .collect();
        for (key, value) in fitted {
            suffix.insert(key, value);
        }
    }
    // Which tiles the suffix can preview (every previewable channel fitted).
    let mut exact = Vec::new();
    let mut ok = Vec::new();
    for &t in tiles {
        if kinds.iter().all(|&kind| suffix.get((kind, t)).flatten().is_some()) {
            ok.push(t);
        } else {
            exact.push(t);
        }
    }
    // The accumulation after layer k; for the non-affine channels also the one the composite
    // shows (the last previewed one, else from the layers before the edit).
    let base: HashMap<usize, crate::TilePixels> = crate::evaluate_pixels(&with_layers(ts, ts.layers[..=k].to_vec(), &kinds), ctx, &ok, Some(content)).into_iter().collect();
    let unknown: Vec<usize> = ok.iter().copied().filter(|&t| local.iter().any(|&kind| !suffix.before.contains_key(&(kind, t)))).collect();
    if !unknown.is_empty() {
        for (t, channels) in crate::evaluate_pixels(&with_layers(ts, old[..=k].to_vec(), &local), ctx, &unknown, Some(content)) {
            for (kind, px) in channels {
                suffix.before.insert((kind, t), Arc::new(Packed::pack(&px)));
            }
        }
    }
    let shown: HashMap<(ChannelKind, usize), Vec<[f32; 4]>> = ok
        .iter()
        .flat_map(|&t| local.iter().map(move |&kind| (kind, t)))
        .filter_map(|(kind, t)| Some(((kind, t), read_tile(composite, kind, t)?)))
        .collect();
    let mut jobs = Vec::new();
    for &t in &ok {
        for (kind, x) in &base[&t] {
            let f = suffix.get((*kind, t)).flatten().expect("checked above");
            let before = if local.contains(kind) {
                match (suffix.before.get(&(*kind, t)), shown.get(&(*kind, t))) {
                    (Some(b), Some(s)) => Some((b.clone(), s)),
                    _ => None,
                }
            } else {
                None
            };
            jobs.push((t, *kind, x.clone(), f, before));
        }
    }
    let mut results: Vec<(usize, ChannelKind, Vec<[f32; 4]>)> = jobs
        .into_par_iter()
        .map(|(t, kind, x, f, before)| {
            let a = f.a.unpack();
            let px: Vec<[f32; 4]> = match before {
                // Not affine: move the shown result along the secant by the change of the backdrop.
                Some((before, shown)) => {
                    let before = before.unpack();
                    x.iter()
                        .zip(&before)
                        .zip(a.iter().zip(shown))
                        .map(|((x, x0), (a, s))| {
                            let mut o = *s;
                            for c in 0..3 {
                                if x[c] != x0[c] {
                                    o[c] = s[c] + a[c] * (x[c] - x0[c]);
                                }
                            }
                            o
                        })
                        .collect()
                }
                None => {
                    let b = f.b.unpack();
                    x.iter().zip(a.iter().zip(&b)).map(|(x, (a, b))| [a[0] * x[0] + b[0], a[1] * x[1] + b[1], a[2] * x[2] + b[2], b[3]]).collect()
                }
            };
            (t, kind, px)
        })
        .collect();
    let packed: Vec<((ChannelKind, usize), Arc<Packed>)> = ok
        .par_iter()
        .flat_map_iter(|&t| {
            let base = &base;
            local.iter().filter_map(move |kind| base[&t].iter().find(|(k, _)| k == kind).map(|(_, x)| ((*kind, t), Arc::new(Packed::pack(x)))))
        })
        .collect();
    suffix.before.extend(packed);
    // The channels the suffix cannot preview, exactly (all layers, those channels only).
    if !rest.is_empty() && !ok.is_empty() {
        for (t, channels) in crate::evaluate_pixels(&with_layers(ts, ts.layers.clone(), &rest), ctx, &ok, Some(content)) {
            results.extend(channels.into_iter().map(|(kind, px)| (t, kind, Arc::unwrap_or_clone(px))));
        }
    }
    let mut changed = ChangedTiles::new();
    let encoded: Vec<(usize, ChannelKind, Vec<half::f16>)> = {
        let composite = &*composite;
        results.into_par_iter().filter_map(|(t, kind, px)| Some((t, kind, composite.encode_tile(kind, &px)?))).collect()
    };
    for (t, kind, data) in encoded {
        if composite.store_tile(kind, t, &data) {
            changed.entry(kind).or_default().push(t);
        }
    }
    for list in changed.values_mut() {
        list.sort_unstable();
    }
    exact.sort_unstable();
    (changed, exact)
}

/// The texels `composite` shows for a tile of a channel, as `[v0, v1, v2, alpha]` (a scalar
/// channel repeats its value, alpha 1).
fn read_tile(composite: &Composite, kind: ChannelKind, t: usize) -> Option<Vec<[f32; 4]>> {
    let img = composite.channels.get(&kind)?;
    let comps = img.comps();
    let mut buf = vec![0.0f32; TILE_TEXELS * comps];
    img.read_tile(t, &mut buf);
    Some(
        buf.chunks_exact(comps)
            .map(|p| match comps {
                1 => [p[0], p[0], p[0], 1.0],
                _ => [p[0], p[1], p[2], p[3]],
            })
            .collect(),
    )
}

/// `A` and `B` from the suffix evaluated on backdrops `x0` and `x1` (results `s0`, `s1`); `None`
/// when a component cannot be solved (both backdrops equal there and the results differ).
fn fit(s0: &[[f32; 4]], s1: &[[f32; 4]], x0: &[f32; 4], x1: &[f32; 4]) -> Option<Affine> {
    debug_assert_eq!(s0.len(), TILE_TEXELS);
    let mut a = vec![[0.0f32; 4]; TILE_TEXELS];
    let mut b = vec![[0.0f32; 4]; TILE_TEXELS];
    for c in 0..3 {
        let dx = x1[c] - x0[c];
        let solvable = dx.abs() > 1e-3;
        for i in 0..TILE_TEXELS {
            let (v0, v1) = (s0[i][c], s1[i][c]);
            if !(v0.is_finite() && v1.is_finite()) {
                return None;
            }
            if solvable {
                let slope = (v1 - v0) / dx;
                a[i][c] = slope;
                b[i][c] = v0 - slope * x0[c];
            } else if v0 == v1 {
                b[i][c] = v0;
            } else {
                return None;
            }
        }
    }
    for i in 0..TILE_TEXELS {
        // The backdrop is opaque either way: alpha does not depend on it.
        if s0[i][3] != s1[i][3] {
            return None;
        }
        b[i][3] = s0[i][3];
    }
    Some(Affine { a: Packed::pack(&a), b: Packed::pack(&b) })
}
