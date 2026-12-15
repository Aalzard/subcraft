//! Stroke targets: the images a stroke writes, their pre-stroke snapshots, and the texel update.
//!
//! Every write recomputes texels from the PRE-STROKE snapshot (an O(1) copy-on-write clone taken
//! when the stroke begins) and the stroke coverage, so repeated passes over the same texels never
//! compound: the stroke reaches at most `stroke_opacity`.

use std::collections::BTreeMap;
use std::sync::Arc;

use subcraft_core::{ChannelKind, EffectId, LayerId, ResourceId, normal};
use subcraft_doc::{ContentEffectKind, LayerContent, MaskEffectKind, TextureSet, empty_paint_image};
use subcraft_image::{TILE_TEXELS, TiledImage};

use crate::settings::{BrushMaterial, NormalPaintBlend, PaintTarget, StrokeMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKey {
    Channel(ChannelKind),
    MaskBase,
    EffectChannel(EffectId, ChannelKind),
    MaskEffect(EffectId),
}

impl ImageKey {
    /// The material channel this image holds (`None` for mask rasters).
    pub fn channel(self) -> Option<ChannelKind> {
        match self {
            ImageKey::Channel(k) | ImageKey::EffectChannel(_, k) => Some(k),
            ImageKey::MaskBase | ImageKey::MaskEffect(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintError {
    LayerNotFound,
    /// Content strokes need a paint layer.
    NotAPaintLayer,
    /// The raster is derived from editable anchors, so a brush must not overwrite it.
    EditablePath,
    /// The raster is rendered from an editable text decal, so a brush must not overwrite it.
    EditableText,
    NoMask,
    /// The selected effect is missing or is not a Paint effect.
    NotAPaintEffect,
    /// No enabled brush channel exists in the texture set.
    NothingToPaint,
    /// The target image or geometry resolution differs from the texture set's.
    ResolutionMismatch,
    /// Clone strokes need a source point (Ctrl+click on the model).
    NoCloneSource,
    /// The layer is an instance of another layer: strokes go into the source.
    Instance,
    /// The layer, or a folder it is in, is hidden: strokes on it would be invisible (#776).
    LayerHidden,
}

impl std::fmt::Display for PaintError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            PaintError::LayerNotFound => "layer not found",
            PaintError::NotAPaintLayer => "only paint layers can be painted",
            PaintError::EditablePath => "use the Pen tool to edit this path, or create a paint layer for brushing",
            PaintError::EditableText => "use the Text tool to edit this text, or create a paint layer for brushing",
            PaintError::NoMask => "layer has no mask",
            PaintError::NotAPaintEffect => "the selected effect is not a Paint effect",
            PaintError::NothingToPaint => "no enabled brush channel in this texture set",
            PaintError::ResolutionMismatch => "resolution mismatch",
            PaintError::NoCloneSource => "set a clone source first: Ctrl+click the model",
            PaintError::Instance => "this layer is an instance: paint on its source layer",
            PaintError::LayerHidden => "this layer is hidden: show it to paint on it",
        };
        f.write_str(s)
    }
}

impl std::error::Error for PaintError {}

pub struct TargetImage {
    pub key: ImageKey,
    pub snapshot: TiledImage,
    /// Brush value (replicated for scalars).
    pub value: [f32; 3],
    /// Number of value components; images with alpha store it after them.
    pub value_comps: usize,
    pub has_alpha: bool,
    pub texture: Option<ResourceId>,
    pub normal_blend: NormalPaintBlend,
    /// Set when an image stamp paints this image: the stroke source holds slopes / heights.
    pub stamp: Option<crate::settings::StampKind>,
    /// How painted values combine with what the layer already holds (Polygon Fill's blending
    /// mode; strokes paint Normal). Uses the layer blending math (W3C: a transparent texel
    /// takes the value unblended).
    pub blend: subcraft_doc::BlendMode,
    /// The layer's alpha lock: strokes keep this image's coverage and only change its values.
    pub alpha_lock: bool,
}

/// Why a stroke on `layer` with `target` would be refused by [`begin_targets`], checked without
/// snapshotting anything (cheap enough for every frame the cursor moves): `None` when it paints.
pub fn target_blocker(ts: &TextureSet, layer: LayerId, target: PaintTarget, material: &BrushMaterial) -> Option<PaintError> {
    let Some(l) = ts.find(layer) else { return Some(PaintError::LayerNotFound) };
    let any_channel = || material.channels.iter().any(|(k, c)| c.enabled && ts.has_channel(*k));
    match target {
        PaintTarget::MaskBase => l.mask.is_none().then_some(PaintError::NoMask),
        PaintTarget::MaskEffect(id) => match &l.mask {
            None => Some(PaintError::NoMask),
            Some(mask) => (!mask.effects.iter().any(|e| e.id == id && matches!(e.kind, MaskEffectKind::Paint { .. }))).then_some(PaintError::NotAPaintEffect),
        },
        PaintTarget::Content => match &l.content {
            LayerContent::Paint(p) if p.path.is_some() => Some(PaintError::EditablePath),
            LayerContent::Paint(p) if p.text.is_some() => Some(PaintError::EditableText),
            LayerContent::Paint(_) => (!any_channel()).then_some(PaintError::NothingToPaint),
            _ => Some(PaintError::NotAPaintLayer),
        },
        PaintTarget::ContentEffect(id) => {
            if !l.content_effects.iter().any(|e| e.id == id && matches!(e.kind, ContentEffectKind::Paint { .. })) {
                Some(PaintError::NotAPaintEffect)
            } else {
                (!any_channel()).then_some(PaintError::NothingToPaint)
            }
        }
    }
}

/// Snapshot the images a stroke will write.
pub fn begin_targets(ts: &TextureSet, layer: LayerId, target: PaintTarget, material: &BrushMaterial) -> Result<Vec<TargetImage>, PaintError> {
    let l = ts.find(layer).ok_or(PaintError::LayerNotFound)?;
    let res = ts.resolution;
    let check = |img: &TiledImage| if img.width() == res && img.height() == res { Ok(()) } else { Err(PaintError::ResolutionMismatch) };
    match target {
        PaintTarget::MaskBase => {
            let mask = l.mask.as_ref().ok_or(PaintError::NoMask)?;
            check(&mask.base)?;
            Ok(vec![TargetImage {
                key: ImageKey::MaskBase,
                snapshot: mask.base.clone(),
                value: [material.mask_value; 3],
                value_comps: 1,
                has_alpha: false,
                texture: None,
                normal_blend: NormalPaintBlend::Replace,
                stamp: None,
                blend: subcraft_doc::BlendMode::Normal,
                alpha_lock: false,
            }])
        }
        PaintTarget::MaskEffect(id) => {
            let mask = l.mask.as_ref().ok_or(PaintError::NoMask)?;
            let effect = mask.effects.iter().find(|e| e.id == id).ok_or(PaintError::NotAPaintEffect)?;
            let MaskEffectKind::Paint { image } = &effect.kind else { return Err(PaintError::NotAPaintEffect) };
            check(image)?;
            // Paint effects hold (value, alpha): painting adds coverage, erasing removes it.
            Ok(vec![TargetImage {
                key: ImageKey::MaskEffect(id),
                snapshot: image.clone(),
                value: [material.mask_value; 3],
                value_comps: 1,
                has_alpha: true,
                texture: None,
                normal_blend: NormalPaintBlend::Replace,
                stamp: None,
                blend: subcraft_doc::BlendMode::Normal,
                alpha_lock: false,
            }])
        }
        PaintTarget::Content => {
            let LayerContent::Paint(paint) = &l.content else { return Err(PaintError::NotAPaintLayer) };
            if paint.path.is_some() { return Err(PaintError::EditablePath); }
            // The next text edit re-renders the layer's channels, which would discard the paint.
            if paint.text.is_some() { return Err(PaintError::EditableText); }
            channel_targets(ts, &paint.channels, material, ImageKey::Channel, paint.alpha_lock)
        }
        PaintTarget::ContentEffect(id) => {
            let effect = l.content_effects.iter().find(|e| e.id == id).ok_or(PaintError::NotAPaintEffect)?;
            let ContentEffectKind::Paint { channels } = &effect.kind else { return Err(PaintError::NotAPaintEffect) };
            channel_targets(ts, channels, material, |k| ImageKey::EffectChannel(id, k), false)
        }
    }
}

/// One target per enabled brush channel of the texture set, snapshotting `channels`.
fn channel_targets(
    ts: &TextureSet,
    channels: &BTreeMap<ChannelKind, TiledImage>,
    material: &BrushMaterial,
    key: impl Fn(ChannelKind) -> ImageKey,
    alpha_lock: bool,
) -> Result<Vec<TargetImage>, PaintError> {
    let res = ts.resolution;
    let mut out = Vec::new();
    for (&kind, ch) in material.channels.iter().filter(|(k, c)| c.enabled && ts.has_channel(**k)) {
        let snapshot = channels.get(&kind).cloned().unwrap_or_else(|| empty_paint_image(kind, res));
        if snapshot.width() != res || snapshot.height() != res {
            return Err(PaintError::ResolutionMismatch);
        }
        let n = kind.components();
        let value = if n == 1 { [ch.value.0[0]; 3] } else { ch.value.0 };
        out.push(TargetImage { key: key(kind), snapshot, value, value_comps: n, has_alpha: true,
            texture: material.textures.get(&kind).copied(), normal_blend: material.normal_blend, stamp: None, blend: material.blend_of(kind), alpha_lock });
    }
    if out.is_empty() {
        return Err(PaintError::NothingToPaint);
    }
    Ok(out)
}

impl TargetImage {
    /// New texels of `tile` from the snapshot and coverage, with `k = cov × stroke_opacity`.
    ///
    /// * paint (straight value + alpha): source-over in premultiplied space, i.e. the lerp
    ///   of premultiplied color toward the brush value; alpha → `a + k(1 − a)`;
    /// * erase: alpha → `a(1 − k)`, value kept;
    /// * mask base (no alpha): `lerp(v, brush, k)`; erasing lerps back toward the mask fill.
    ///
    /// With the alpha lock on, alpha never changes: paint moves the value toward the brush value
    /// by `k` where the texel is covered, and erasing does nothing.
    pub fn compute_tile(&self, tile: usize, cov: &[f32], opacity: f32, mode: StrokeMode, source: Option<&[[f32; 4]]>) -> Vec<f32> {
        let comps = self.snapshot.comps();
        let mut buf = vec![0.0f32; TILE_TEXELS * comps];
        self.snapshot.read_tile(tile, &mut buf);
        let n = self.value_comps;
        let fill = self.snapshot.fill();
        for (i, (px, &c)) in buf.chunks_exact_mut(comps).zip(cov).enumerate() {
            let src = source.map_or([self.value[0], self.value[1], self.value[2], 1.0], |s| s[i]);
            // Erasing is independent of the current material image, just like flat-value erasing.
            let texture_alpha = if matches!(mode, StrokeMode::Paint | StrokeMode::Clone) { src[3].clamp(0.0, 1.0) } else { 1.0 };
            let k = (c * opacity * texture_alpha).clamp(0.0, 1.0);
            if k <= 0.0 {
                continue;
            }
            match (self.has_alpha, mode) {
                (true, StrokeMode::Paint | StrokeMode::Clone) => {
                    let a0 = px[n];
                    if self.alpha_lock && a0 <= 0.0 { continue; }
                    let a = if self.alpha_lock { a0 } else { a0 + k * (1.0 - a0) };
                    let mut value = [src[0], src[1], src[2]];
                    let is_normal = self.key.channel() == Some(ChannelKind::Normal);
                    // Only a stamp stroke supplies a per-texel slope; a polygon fill with a stamp
                    // brush has none, and its brush value must not be read as a slope.
                    if is_normal && self.stamp == Some(crate::settings::StampKind::Normal) && source.is_some() {
                        // Stamp source = summed slope: whiteout it over what this layer already holds.
                        let base = if a0 > 0.0 { [px[0], px[1], px[2]] } else { [0.5, 0.5, 1.0] };
                        value = crate::image_stamp::blend_slope(base, [src[0], src[1]]);
                    } else if is_normal && self.normal_blend == NormalPaintBlend::Detail && a0 > 0.0 {
                        let combined = normal::reoriented([px[0], px[1], px[2]], value);
                        // Transparent backdrop contributes only the source, as in W3C blending.
                        for j in 0..3 { value[j] += a0 * (combined[j] - value[j]); }
                    } else if self.blend != subcraft_doc::BlendMode::Normal && a0 > 0.0 {
                        use subcraft_doc::blend_math::{BlendTarget, blend_fn};
                        let base = if n >= 3 { [px[0], px[1], px[2]] } else { [px[0]; 3] };
                        let target = self.key.channel().map_or(BlendTarget::MASK, BlendTarget::for_channel);
                        let blended = blend_fn(self.blend, base, value, target);
                        for j in 0..3 { value[j] += a0 * (blended[j] - value[j]); }
                    }
                    for i in 0..n {
                        px[i] = if self.alpha_lock { px[i] + (value[i] - px[i]) * k } else { (px[i] * a0 * (1.0 - k) + value[i] * k) / a };
                    }
                    if is_normal {
                        let unit = normal::encode(normal::decode([px[0], px[1], px[2]]));
                        px[..3].copy_from_slice(&unit);
                    }
                    px[n] = a;
                }
                (true, StrokeMode::Erase | StrokeMode::Smudge) => if !self.alpha_lock { px[n] *= 1.0 - k },
                (false, mode) => {
                    // A mask has no alpha: painting moves it to the brush's mask value, erasing to
                    // black (hidden), as painters expect; smudge settles back to the background.
                    let to = match mode {
                        StrokeMode::Paint | StrokeMode::Clone if self.blend != subcraft_doc::BlendMode::Normal => {
                            subcraft_doc::blend_math::blend_fn(self.blend, [px[0]; 3], [src[0]; 3], subcraft_doc::blend_math::BlendTarget::MASK)[0]
                        }
                        StrokeMode::Paint | StrokeMode::Clone => src[0],
                        StrokeMode::Erase => 0.0,
                        StrokeMode::Smudge => fill[0],
                    };
                    px[0] += (to - px[0]) * k;
                }
            }
        }
        buf
    }
}

/// [`store`] for tiles already encoded with [`subcraft_image::TiledImage::encode_tile`] (encoded in
/// parallel by the caller; the result is the same as storing the f32 values).
pub fn store_encoded(ts: &mut TextureSet, layer: LayerId, writes: Vec<(ImageKey, usize, Box<[half::f16]>)>) -> Result<(), PaintError> {
    let res = ts.resolution;
    let l = ts.find_mut(layer).ok_or(PaintError::LayerNotFound)?;
    for (key, tile, data) in writes {
        match key {
            ImageKey::MaskBase => l.mask.as_mut().ok_or(PaintError::NoMask)?.base.write_encoded_tile(tile, data),
            ImageKey::Channel(kind) => {
                let LayerContent::Paint(p) = &mut l.content else { return Err(PaintError::NotAPaintLayer) };
                p.channel_mut(kind, res).write_encoded_tile(tile, data);
            }
            ImageKey::EffectChannel(id, kind) => {
                let effect = l.content_effects.iter_mut().find(|e| e.id == id).ok_or(PaintError::NotAPaintEffect)?;
                Arc::make_mut(effect).kind.paint_channel_mut(kind, res).ok_or(PaintError::NotAPaintEffect)?.write_encoded_tile(tile, data);
            }
            ImageKey::MaskEffect(id) => {
                let mask = l.mask.as_mut().ok_or(PaintError::NoMask)?;
                let effect = mask.effects.iter_mut().find(|e| e.id == id).ok_or(PaintError::NotAPaintEffect)?;
                let MaskEffectKind::Paint { image } = &mut Arc::make_mut(effect).kind else { return Err(PaintError::NotAPaintEffect) };
                image.write_encoded_tile(tile, data);
            }
        }
    }
    Ok(())
}

/// Write computed tiles into the live layer (creating channel images on first use).
pub fn store(ts: &mut TextureSet, layer: LayerId, writes: &[(ImageKey, usize, Vec<f32>)]) -> Result<(), PaintError> {
    let res = ts.resolution;
    let l = ts.find_mut(layer).ok_or(PaintError::LayerNotFound)?;
    for (key, tile, data) in writes {
        match key {
            ImageKey::MaskBase => l.mask.as_mut().ok_or(PaintError::NoMask)?.base.write_tile(*tile, data),
            ImageKey::Channel(kind) => {
                let LayerContent::Paint(p) = &mut l.content else { return Err(PaintError::NotAPaintLayer) };
                p.channel_mut(*kind, res).write_tile(*tile, data);
            }
            ImageKey::EffectChannel(id, kind) => {
                let effect = l.content_effects.iter_mut().find(|e| e.id == *id).ok_or(PaintError::NotAPaintEffect)?;
                Arc::make_mut(effect).kind.paint_channel_mut(*kind, res).ok_or(PaintError::NotAPaintEffect)?.write_tile(*tile, data);
            }
            ImageKey::MaskEffect(id) => {
                let mask = l.mask.as_mut().ok_or(PaintError::NoMask)?;
                let effect = mask.effects.iter_mut().find(|e| e.id == *id).ok_or(PaintError::NotAPaintEffect)?;
                let MaskEffectKind::Paint { image } = &mut Arc::make_mut(effect).kind else { return Err(PaintError::NotAPaintEffect) };
                image.write_tile(*tile, data);
            }
        }
    }
    Ok(())
}
