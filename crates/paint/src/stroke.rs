//! A paint stroke: path → stamps → coverage → texel writes into the live layer.
//!
//! Straight lines, lazy mouse and symmetry all feed the same pipeline: screen samples are
//! resampled at the brush spacing, jittered, ray-cast through the view camera (and through each
//! symmetry-mirrored camera), and the resulting stamps are applied by the tile kernel.

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Vec2, Vec3};
use rayon::prelude::*;
use subcraft_core::LayerId;
use subcraft_doc::{Projection, ProjectionMode, ResourceStore, TextureSet};
use subcraft_image::{TILE_TEXELS, TILE_SIZE, TiledImage, Wrap};
use subcraft_materials::TextureSetGeometry;
use subcraft_mesh::{Bvh, DisplacedSurface, Mesh, RayHit};

use crate::camera::Camera;
use crate::depth::{DepthCache, DepthMap};
use crate::kernel::{KernelInput, TexelSample, TileWork, UvView};
use crate::path::{PathSample, ScreenPath, rand01};
use crate::settings::{Alignment, BrushMaterial, BrushSettings, SizeContext, SizeSpace, ImageStamp, StampKind, PaintTarget, PolygonFillMode, PolygonHitTest, StrokeMode, StrokeOptions};
use crate::stamp::{Dab, Stamp, resolve_overlap};
use crate::target::{ImageKey, PaintError, TargetImage, begin_targets, store};

/// Scene inputs a stroke reads.
#[derive(Clone, Copy)]
pub struct PaintContext<'a> {
    pub mesh: &'a Mesh,
    pub bvh: &'a Bvh,
    /// Geometry of the texture set being painted (slot + resolution).
    pub geometry: &'a TextureSetGeometry,
    pub camera: &'a Camera,
    pub depth: &'a DepthCache,
    /// The displacement preview's surface: rays hit it instead of the modelled mesh (reported on
    /// the modelled mesh), so the brush lands where the displaced surface is drawn.
    pub displaced: Option<&'a DisplacedSurface>,
}

impl PaintContext<'_> {
    /// The surface under a ray: the displaced one while the preview is on, else the mesh.
    pub fn cast(&self, origin: Vec3, dir: Vec3, accept: impl Fn(u32) -> bool) -> Option<RayHit> {
        match self.displaced {
            Some(d) => d.intersect_filtered(origin, dir, 0.0, f32::INFINITY, accept),
            None => self.bvh.intersect_filtered(origin, dir, 0.0, f32::INFINITY, accept),
        }
    }
}

pub struct Stroke {
    layer: LayerId,
    mode: StrokeMode,
    settings: BrushSettings,
    options: StrokeOptions,
    images: Vec<TargetImage>,
    coverage: HashMap<usize, Box<[f32]>>,
    path: ScreenPath,
    stamp_count: u32,
    /// Pen pressure for the stamps placed next (1 for a mouse).
    pressure: f32,
    /// Pen tilt / rotation for the stamps placed next (`None` for a mouse).
    pen_pose: Option<crate::settings::PenPose>,
    last_depth: Option<f32>,
    alpha: Option<Arc<subcraft_image::Bitmap>>,
    stencil: Option<Arc<crate::stencil::Stencil>>,
    parts: Option<subcraft_doc::PartMask>,
    projection: Projection,
    texture_tiling: bool,
    albedo_filter: subcraft_image::TextureFilter,
    resources: ResourceStore,
    camera_projection: bool,
    /// The view the stroke started in: projects images and anchors the clone offset.
    view_camera: Option<Camera>,
    clone: Option<CloneSource>,
    /// 2D-view clone: the texture position copied from and the UV offset from the stroke to it.
    uv_clone: Option<UvClone>,
    /// 2D-view strokes: where the texture sits in the 2D view (stencil masking).
    uv_view: Option<UvView>,
    /// Quick mask: paint lands only where this single-channel image is white.
    quick_mask: Option<TiledImage>,
    /// Smudge: live copies of the target images (the snapshots stay pre-stroke) and the paint
    /// carried along (premultiplied value, alpha) per stroke copy and image.
    work: Vec<TiledImage>,
    carried: Vec<Option<[f32; 4]>>,
    /// Push smudge: the previous stamp's surface point and UV per stroke copy, and where each
    /// texel's paint comes from so far.
    push_prev: Vec<Option<(Vec3, Vec2)>>,
    push_field: Option<crate::push::Field>,
    /// Average UV units per object unit of the painted texture set (2D-view strokes).
    uv_per_unit: Option<f32>,
    raster: RasterCache,
    preview: LivePreview,
    /// Normal-map / height stamp brush and its image.
    stamp: Option<(ImageStamp, Arc<subcraft_image::Bitmap>)>,
    /// Per tile and texel `[sum weight*v0, sum weight*v1, sum weight]` of the stamps laid so far.
    stamp_acc: HashMap<usize, Box<[[f32; 3]]>>,
    /// Brush-stamp material mapping: the channel images follow each dab instead of the mesh.
    dab_mapping: bool,
    /// Per tile and texel, the dab that owns it ([`KernelInput::lay_dab`]).
    dab_acc: HashMap<usize, Box<[[f32; 7]]>>,
    /// Tiled stamp mode: UV origin and the UV size of one image repeat, fixed by the first stamp.
    tile_ref: Option<(Vec2, f32)>,
    /// Heal: coarse averages of each target image's snapshot, made on the first healed write.
    heal_low: std::sync::OnceLock<Vec<crate::heal::LowPass>>,
    /// Heal: coarse cells across the texture, from the brush size of the first stamps.
    heal_cells: Option<u32>,
}

/// Live preview of expensive strokes: while the brush touches more than `tiles` tiles per stamp,
/// only every `stride`-th stamp is applied to the layer as the pen moves; the others wait in
/// `deferred` and are applied in one batched pass when the stroke ends. Coverage accumulates as
/// `1 - prod(1 - a_i)`, which does not depend on stamp order, so the final texels equal the exact
/// stroke up to float rounding.
#[derive(Clone)]
struct LivePreview {
    /// Tiles per stamp above which stamps are thinned out; 0 disables the preview.
    tiles: usize,
    /// Tiles the last applied batch touched (the cost estimate).
    last_tiles: usize,
    deferred: Vec<Stamp>,
}

/// At most this many stamps are skipped between two applied ones.
const PREVIEW_MAX_STRIDE: usize = 3;

/// The visible texel samples of every tile the stroke touched, per camera: later stamps on the
/// same tile skip rasterizing and the visibility test (a pen stroke stamps the same tiles again
/// and again). Dropped when the cameras, mesh or visibility settings change. Past `limit`
/// samples the tiles used longest ago are evicted, never those of the batch being applied: a
/// large brush at 4096² fills the limit within a few frames, and dropping everything then made
/// the next frame rasterize every tile under the brush again (a ~200 ms hitch every 7-11 frames).
#[derive(Clone)]
struct RasterCache {
    enabled: bool,
    key: Option<RasterKey>,
    /// Samples, and the batch that last used them.
    tiles: HashMap<(usize, usize), (Arc<[TexelSample]>, u64)>,
    samples: usize,
    /// Batches applied so far (the clock of the use stamps).
    batch: u64,
    limit: usize,
}

type RasterKey = (Vec<Camera>, Alignment, Option<u32>, u32, u32, usize);

/// About 120 MB of cached samples.
const RASTER_CACHE_SAMPLES: usize = 3_000_000;

impl RasterCache {
    /// Evict the tiles used longest ago until at most three quarters of the limit is held
    /// (headroom, so the next batches do not evict again at once). Tiles of the current batch stay.
    fn evict(&mut self) {
        if self.samples <= self.limit {
            return;
        }
        let target = self.limit / 4 * 3;
        let mut old: Vec<((usize, usize), u64, usize)> =
            self.tiles.iter().filter(|(_, (_, used))| *used < self.batch).map(|(k, (s, used))| (*k, *used, s.len())).collect();
        old.sort_by_key(|&(k, used, _)| (used, k));
        for (k, _, n) in old {
            if self.samples <= target {
                break;
            }
            self.tiles.remove(&k);
            self.samples -= n;
        }
    }
}

/// Where a clone stroke copies from: an object-space surface point, and the screen offset from
/// the stroke's own position to it (fixed by the first dab, then kept so later strokes align).
#[derive(Clone, Copy, Debug, PartialEq)]
struct CloneSource {
    point: Vec3,
    offset: Option<Vec2>,
}

/// Where a 2D-view clone stroke copies from: a texture position, and the UV offset from the
/// stroke's own position to it (fixed by the first dab, then kept so later strokes align).
#[derive(Clone, Copy, Debug, PartialEq)]
struct UvClone {
    source: Vec2,
    offset: Option<Vec2>,
}

/// Per-tile texel remapping for the image sources (clone / camera projection).
enum Remap {
    None,
    /// Clone: the UV of the surface point each covered texel copies from.
    Clone(Vec<Option<[f32; 2]>>),
    /// Camera projection: image coordinates of each covered texel as seen from the stroke's view.
    Camera(Vec<Option<[f32; 2]>>),
}

impl Stroke {
    /// Start a stroke on `layer`, snapshotting the target images (O(1) copy-on-write clones).
    pub fn begin(
        ts: &TextureSet,
        layer: LayerId,
        target: PaintTarget,
        mode: StrokeMode,
        settings: BrushSettings,
        options: StrokeOptions,
        material: &BrushMaterial,
    ) -> Result<Self, PaintError> {
        let images = begin_targets(ts, layer, target, material)?;
        let dab_mapping = material.mapping == crate::settings::MaterialMapping::BrushStamp
            && mode == StrokeMode::Paint
            && images.iter().any(|i| i.texture.is_some());
        Ok(Self {
            layer,
            mode,
            settings,
            options,
            images,
            coverage: HashMap::new(),
            path: ScreenPath::new(),
            stamp_count: 0,
            pressure: 1.0,
            pen_pose: None,
            last_depth: None,
            alpha: None,
            stencil: None,
            parts: ts.find(layer).and_then(|l| l.parts.clone()),
            projection: material.projection,
            texture_tiling: material.texture_tiling,
            albedo_filter: ts.albedo_filter,
            resources: ResourceStore::default(),
            camera_projection: material.camera_projection,
            view_camera: None,
            clone: None,
            uv_clone: None,
            uv_view: None,
            quick_mask: None,
            work: Vec::new(),
            carried: Vec::new(),
            push_prev: Vec::new(),
            push_field: None,
            uv_per_unit: None,
            raster: RasterCache {
                enabled: std::env::var_os("SUBCRAFT_NO_RASTER_CACHE").is_none(),
                key: None,
                tiles: HashMap::new(),
                samples: 0,
                batch: 0,
                limit: RASTER_CACHE_SAMPLES,
            },
            preview: LivePreview { tiles: if std::env::var_os("SUBCRAFT_NO_STROKE_PREVIEW").is_some() { 0 } else { 32 }, last_tiles: 0, deferred: Vec::new() },
            stamp: None,
            stamp_acc: HashMap::new(),
            dab_mapping,
            dab_acc: HashMap::new(),
            tile_ref: None,
            heal_low: std::sync::OnceLock::new(),
            heal_cells: None,
        })
    }

    /// The original stamping path: rasterize and visibility-test every touched tile again for each
    /// stamp and rewrite all of them (used to
    /// check that the per-stroke sample cache and the unchanged-tile skip change nothing).
    pub fn without_raster_cache(mut self) -> Self {
        self.raster.enabled = false;
        self
    }

    /// Cap the per-stroke sample cache at `samples` texel samples (tests use a tiny cap to evict
    /// on every batch; the default holds about 120 MB).
    pub fn with_raster_cache_limit(mut self, samples: usize) -> Self {
        self.raster.limit = samples;
        self
    }

    /// Texel samples the per-stroke cache holds now (diagnostics and tests).
    pub fn raster_cache_samples(&self) -> usize {
        self.raster.samples
    }

    /// Thin out the stamps applied while drawing once a stamp touches more than `tiles` tiles
    /// (`0`: never); the skipped ones are applied by [`Stroke::flush_deferred`].
    pub fn with_live_preview(mut self, tiles: usize) -> Self {
        self.preview.tiles = tiles;
        self
    }

    /// Apply the stamps the live preview skipped (call at the end of the stroke, after `finish`).
    pub fn flush_deferred(&mut self, ts: &mut TextureSet, ctx: &PaintContext) -> Result<Vec<usize>, PaintError> {
        if self.preview.deferred.is_empty() {
            return Ok(Vec::new());
        }
        self.check(ts, ctx)?;
        let stamps = std::mem::take(&mut self.preview.deferred);
        let cameras = self.cameras(ctx);
        let alignment = self.settings.alignment;
        self.apply_stamps(ts, ctx, &cameras, &stamps, alignment, true)
    }

    /// Clone from `point` (object space). `offset` is the screen offset kept from an earlier
    /// stroke; `None` lets the first dab define it.
    pub fn with_clone(mut self, point: Vec3, offset: Option<Vec2>) -> Self {
        self.clone = Some(CloneSource { point, offset });
        self
    }

    /// 2D-view clone from texture position `source` (UV 0..1). `offset` is the UV offset kept
    /// from an earlier stroke; `None` lets the first dab define it.
    pub fn with_uv_clone(mut self, source: Vec2, offset: Option<Vec2>) -> Self {
        self.uv_clone = Some(UvClone { source, offset });
        self
    }

    /// The 2D-view clone offset in UV units, once the first dab has fixed it.
    pub fn uv_clone_offset(&self) -> Option<Vec2> {
        self.uv_clone.and_then(|c| c.offset)
    }

    /// 2D-view strokes: where the texture is drawn in the 2D view, so a stencil laid over that
    /// view masks the stroke like it masks a 3D stroke. `None`: the stencil is not used in UV.
    pub fn with_uv_view(mut self, view: Option<UvView>) -> Self {
        self.uv_view = view;
        self
    }

    /// Restrict the stroke to the white of a quick mask (one channel, the texture set's
    /// resolution; 0 blocks, 1 lets paint through). A mask of another size is ignored.
    pub fn with_quick_mask(mut self, mask: Option<TiledImage>) -> Self {
        self.quick_mask = mask;
        self
    }

    /// The clone offset in screen pixels, once the first dab has fixed it.
    pub fn clone_offset(&self) -> Option<Vec2> {
        self.clone.and_then(|c| c.offset)
    }

    /// Use a brush alpha (tip image: white paints) instead of the round procedural tip.
    pub fn with_alpha(mut self, alpha: Option<Arc<subcraft_image::Bitmap>>) -> Self {
        self.alpha = alpha;
        self
    }

    /// Paint with an image stamp (normal map / height): only paint strokes on the stamp's channel
    /// use it. Needs the decoded image; `None` leaves an ordinary brush.
    pub fn with_stamp(mut self, stamp: Option<ImageStamp>, image: Option<Arc<subcraft_image::Bitmap>>) -> Self {
        if let (Some(stamp), Some(image)) = (stamp, image)
            && self.mode == StrokeMode::Paint
        {
            let channel = stamp.kind.channel();
            let mut any = false;
            for img in self.images.iter_mut().filter(|i| i.key.channel() == Some(channel)) {
                img.stamp = Some(stamp.kind);
                any = true;
            }
            if any { self.stamp = Some((stamp, image)); }
        }
        self
    }

    /// Capture immutable image sources at stroke start. A missing source paints nothing.
    pub fn with_resources(mut self, resources: &ResourceStore) -> Self {
        for img in &self.images {
            if let Some(resource) = img.texture.and_then(|id| resources.get(id)) {
                self.resources.insert_shared(resource.clone());
            }
        }
        self
    }

    /// Mask the stroke with a screen-space stencil (white paints, black blocks).
    pub fn with_stencil(mut self, stencil: Option<Arc<crate::stencil::Stencil>>) -> Self {
        self.stencil = stencil;
        self
    }

    /// Stamps emitted so far (per view; symmetry mirrors share the index).
    pub fn stamp_count(&self) -> u32 {
        self.stamp_count
    }

    /// Stroke coverage of a tile (0..1 per texel), if the stroke touched it.
    pub fn coverage(&self, tile: usize) -> Option<&[f32]> {
        self.coverage.get(&tile).map(|c| &c[..])
    }

    /// Pen pressure (0..1) applied to the stamps of the following points.
    pub fn set_pressure(&mut self, pressure: f32) {
        self.pressure = pressure.clamp(0.0, 1.0);
    }

    /// Pen tilt and rotation applied to the stamps of the following points (`None`: a mouse, or
    /// a pen that reports neither).
    pub fn set_pen_pose(&mut self, pose: Option<crate::settings::PenPose>) {
        self.pen_pose = pose;
    }

    /// Feed a cursor position; returns the tiles rewritten in `ts`.
    pub fn add_point(&mut self, ts: &mut TextureSet, ctx: &PaintContext, cursor: Vec2) -> Result<Vec<usize>, PaintError> {
        let mut samples = Vec::new();
        let spacing = self.spacing_px(ctx);
        self.path.set_adaptive(self.options.adaptive_smoothing.then_some(crate::path::FAST_STEP_PX));
        self.path.push(cursor, spacing, self.options.lazy_distance_px, self.options.smoothing, &mut samples);
        self.paint_samples(ts, ctx, &samples)
    }

    /// Feed many cursor positions at once (a recorded stroke), painted in one pass instead of one
    /// pass per position. With an orthographic camera the stamps are those of calling
    /// [`Stroke::add_point`] for each position; with a perspective one the stamp spacing uses the
    /// depth known at the start of the batch.
    pub fn add_points(&mut self, ts: &mut TextureSet, ctx: &PaintContext, cursors: &[Vec2]) -> Result<Vec<usize>, PaintError> {
        let mut samples = Vec::new();
        let spacing = self.spacing_px(ctx);
        self.path.set_adaptive(self.options.adaptive_smoothing.then_some(crate::path::FAST_STEP_PX));
        for &cursor in cursors {
            self.path.push(cursor, spacing, self.options.lazy_distance_px, self.options.smoothing, &mut samples);
        }
        self.paint_samples(ts, ctx, &samples)
    }

    /// End of stroke: with `catch_up` the brush glides to the last cursor position.
    pub fn finish(&mut self, ts: &mut TextureSet, ctx: &PaintContext) -> Result<Vec<usize>, PaintError> {
        if !self.options.catch_up {
            return Ok(Vec::new());
        }
        let mut samples = Vec::new();
        let spacing = self.spacing_px(ctx);
        self.path.finish(spacing, &mut samples);
        self.paint_samples(ts, ctx, &samples)
    }

    /// Straight segment from the brush position to `to` (the first call just places the brush).
    pub fn line_to(&mut self, ts: &mut TextureSet, ctx: &PaintContext, to: Vec2) -> Result<Vec<usize>, PaintError> {
        let mut samples = Vec::new();
        let spacing = self.spacing_px(ctx);
        self.path.line_to(to, spacing, &mut samples);
        self.paint_samples(ts, ctx, &samples)
    }

    /// Feed a 2D-view cursor position in texture UV (0..1, origin top-left; `line`: straight
    /// segment). Stamps are UV discs ([`Alignment::Uv`]) with no 3D visibility test, so
    /// hidden and back faces are reachable. Smudge and clone work in UV space, the stencil masks
    /// through the 2D view ([`Stroke::with_uv_view`]) and symmetry mirrors each dab through the
    /// 3D model onto the matching texture position. `texels_per_px` converts the lazy-mouse
    /// distance from view pixels to texels.
    pub fn add_uv_point(&mut self, ts: &mut TextureSet, ctx: &PaintContext, uv: Vec2, line: bool, texels_per_px: f32) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        let res = ctx.geometry.resolution as f32;
        let radius_uv = self.uv_radius(ctx);
        let spacing = (self.settings.spacing * 2.0 * radius_uv * res).max(0.5);
        let mut samples = Vec::new();
        if line {
            self.path.line_to(uv * res, spacing, &mut samples);
        } else {
            self.path.set_adaptive(self.options.adaptive_smoothing.then_some(crate::path::FAST_STEP_PX * texels_per_px.max(1e-3)));
            self.path.push(uv * res, spacing, self.options.lazy_distance_px * texels_per_px.max(0.0), self.options.smoothing, &mut samples);
        }
        self.paint_uv_samples(ts, ctx, &samples, radius_uv)
    }

    /// Brush radius in UV units ([`uv_brush_radius`] with this stroke's 2D view).
    fn uv_radius(&mut self, ctx: &PaintContext) -> f32 {
        let upu = *self.uv_per_unit.get_or_insert_with(|| uv_per_unit(ctx.mesh, ctx.geometry.material_slot));
        uv_brush_radius(&self.settings, ctx.mesh.bounds.diagonal(), upu, self.uv_view)
    }

    /// World radius of the brush in its size space, under the current view.
    fn base_radius(&mut self, ctx: &PaintContext) -> f32 {
        let s = self.settings;
        let diagonal = ctx.mesh.bounds.diagonal();
        let c = match s.size_space {
            SizeSpace::Object => return s.radius(diagonal),
            SizeSpace::Viewport => SizeContext { diagonal, pixels_per_unit: ctx.camera.pixels_per_unit(self.depth_hint(ctx)), viewport_height: ctx.camera.viewport[1] as f32, uv_per_unit: 0.0 },
            SizeSpace::Texture => SizeContext { diagonal, pixels_per_unit: 0.0, viewport_height: 0.0,
                uv_per_unit: *self.uv_per_unit.get_or_insert_with(|| uv_per_unit(ctx.mesh, ctx.geometry.material_slot)) },
        };
        s.radius_in(&c)
    }

    fn paint_uv_samples(&mut self, ts: &mut TextureSet, ctx: &PaintContext, samples: &[PathSample], radius_uv: f32) -> Result<Vec<usize>, PaintError> {
        if samples.is_empty() || radius_uv <= 0.0 || !radius_uv.is_finite() {
            return Ok(Vec::new());
        }
        let s = self.settings;
        let res = ctx.geometry.resolution as f32;
        // The world radius that gives `radius_uv` at the set's average texel density.
        let upu = self.uv_per_unit.unwrap_or(0.0);
        let radius = if upu > 0.0 { radius_uv / upu } else { s.radius(ctx.mesh.bounds.diagonal()) };
        let [size_jitter, flow_jitter, angle_jitter, position_jitter] = s.jitters(self.pressure);
        let pen = s.pen_effect(self.pen_pose);
        let mut stamps = Vec::with_capacity(samples.len());
        for sample in samples {
            let k = self.stamp_count;
            self.stamp_count += 1;
            let scale = (1.0 - size_jitter * rand01(s.seed, k, 0)) * pen.size;
            let flow = s.flow.clamp(0.0, 1.0) * pen.flow * (1.0 - flow_jitter * rand01(s.seed, k, 1));
            let mut angle = (s.angle_deg + angle_jitter * (2.0 * rand01(s.seed, k, 2) - 1.0)).to_radians() + pen.angle;
            if s.follow_path {
                angle += sample.dir.y.atan2(sample.dir.x);
            }
            let mut pos = sample.pos;
            if position_jitter > 0.0 {
                let offset = s.position_jitter_axis.offset(sample.dir, rand01(s.seed, k, 3), rand01(s.seed, k, 4));
                pos += offset * position_jitter * 2.0 * radius_uv * scale * res;
            }
            pos += s.alternate_shift(k, sample.dir) * radius_uv * scale * res;
            stamps.push(Stamp {
                camera: 0,
                screen: pos,
                center: Vec3::ZERO,
                normal: Vec3::Z,
                uv: pos / res,
                tri: 0,
                radius: radius * scale,
                radius_px: 0.0,
                radius_uv: radius_uv * scale,
                flow,
                ceiling: s.pressure_opacity_factor(self.pressure),
                angle,
                roundness: s.roundness * pen.roundness,
                hardness: s.hardness,
                tangent: Vec3::X,
                bitangent: Vec3::Y,
            });
        }
        // Each symmetry copy is numbered like the 3D path's mirrored cameras, so smudge carries
        // one colour per copy (QA 2026-11: shared, the paint picked up on one side of the mirror
        // was dragged onto the other).
        // A fixed count: a copy filtered out in one segment (on the mirror plane, or no surface
        // in reach) must not change it, or smudge resets every carried colour mid-stroke.
        let mut copies = uv_copy_count(&self.options);
        if self.options.has_symmetry() {
            let mirrored: Vec<Stamp> = stamps.iter().flat_map(|st| {
                let copies = uv_symmetry_copies_indexed(ctx, &self.options, st.uv);
                copies.into_iter().map(move |(camera, uv)| Stamp { camera, uv, screen: uv * res, ..*st })
            }).collect();
            copies = copies.max(mirrored.iter().map(|st| st.camera + 1).max().unwrap_or(1));
            stamps.extend(mirrored);
        }
        if self.mode == StrokeMode::Clone && self.settings.clone_heal && self.heal_cells.is_none() {
            self.heal_cells = Some(crate::heal::cells_for(radius_uv));
        }
        if self.mode == StrokeMode::Clone {
            let clone = self.uv_clone.as_mut().ok_or(PaintError::NoCloneSource)?;
            if clone.offset.is_none() {
                clone.offset = Some(clone.source - samples[0].pos / res);
            }
        }
        if self.mode == StrokeMode::Smudge {
            // The 2D view has no projection: every copy uses the view camera.
            let cameras = vec![*ctx.camera; copies];
            if self.settings.smudge_push {
                return self.push_stamps(ts, ctx, &cameras, &stamps, Alignment::Uv, true);
            }
            return self.smudge_stamps(ts, ctx, &cameras, &stamps, Alignment::Uv);
        }
        // Plain stamps don't carry anything: one camera (rasterised once per tile).
        for st in &mut stamps {
            st.camera = 0;
        }
        let stencil = self.uv_view.is_some();
        self.apply_stamps(ts, ctx, std::slice::from_ref(ctx.camera), &stamps, Alignment::Uv, stencil)
    }

    /// Lift the pen without ending the stroke: the next point starts a new path (no line from
    /// the last one), while the coverage, and with it the stroke-opacity cap, carries on. Used
    /// to continue the previous stroke.
    pub fn lift_pen(&mut self) {
        self.path = ScreenPath::new();
        self.last_depth = None;
    }

    fn check(&self, ts: &TextureSet, ctx: &PaintContext) -> Result<(), PaintError> {
        if ctx.geometry.resolution != ts.resolution || ts.material_slot != ctx.geometry.material_slot {
            return Err(PaintError::ResolutionMismatch);
        }
        Ok(())
    }

    /// View camera, its radial copies, then every symmetry mirror of those (all combinations of
    /// enabled planes). Without radial symmetry the list is exactly the mirror list (ADR 0043).
    fn cameras(&self, ctx: &PaintContext) -> Vec<Camera> {
        self.options.copy_cameras(ctx.camera, ctx.mesh.bounds.center())
    }

    fn depth_hint(&self, ctx: &PaintContext) -> f32 {
        self.last_depth.unwrap_or_else(|| ctx.camera.view_depth(ctx.mesh.bounds.center()).max(1e-3))
    }

    fn spacing_px(&mut self, ctx: &PaintContext) -> f32 {
        // The spacing follows the size the pen pressure gives the dabs: with the nominal size, a
        // light contact (a few percent of the diameter) left a dotted line. A mouse is factor 1.
        let r = self.base_radius(ctx) * self.settings.pressure_size_factor(self.pressure) * self.settings.pen_effect(self.pen_pose).size;
        let diameter_px = 2.0 * r * ctx.camera.pixels_per_unit(self.depth_hint(ctx));
        (self.settings.spacing * diameter_px).max(0.5)
    }

    fn paint_samples(&mut self, ts: &mut TextureSet, ctx: &PaintContext, samples: &[PathSample]) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        self.view_camera.get_or_insert(*ctx.camera);
        if self.mode == StrokeMode::Clone {
            let source = self.clone.as_mut().ok_or(PaintError::NoCloneSource)?;
            if source.offset.is_none() {
                let at = ctx.camera.project(source.point).ok_or(PaintError::NoCloneSource)?;
                source.offset = Some(at.truncate() - samples[0].pos);
            }
        }
        let cameras = self.cameras(ctx);
        // Viewport size space: the first dab is sized at the depth of the surface under it, not
        // at the model's centre (a dab on a face nearer than the centre came out too large).
        if self.settings.size_space == SizeSpace::Viewport && self.last_depth.is_none() {
            let (o, d) = ctx.camera.ray(samples[0].pos);
            if let Some(hit) = ctx.bvh.intersect(o, d, 0.0, f32::INFINITY) {
                self.last_depth = Some(ctx.camera.view_depth(o + d * hit.t).max(1e-3));
            }
        }
        let base_radius = self.base_radius(ctx);
        if self.mode == StrokeMode::Clone && self.settings.clone_heal && self.heal_cells.is_none() {
            let upu = *self.uv_per_unit.get_or_insert_with(|| uv_per_unit(ctx.mesh, ctx.geometry.material_slot));
            self.heal_cells = Some(crate::heal::cells_for(base_radius * upu));
        }
        let s = &self.settings;
        let [size_jitter, flow_jitter, angle_jitter, position_jitter] = s.jitters(self.pressure);
        let pen = s.pen_effect(self.pen_pose);
        let roundness = s.roundness * pen.roundness;
        let ceiling = s.pressure_opacity_factor(self.pressure);
        let mut stamps = Vec::new();
        let mut stamp_k: Vec<u32> = Vec::new();
        for sample in samples {
            let k = self.stamp_count;
            self.stamp_count += 1;
            let radius = base_radius * s.pressure_size_factor(self.pressure) * pen.size * (1.0 - size_jitter * rand01(s.seed, k, 0));
            let flow = s.flow.clamp(0.0, 1.0) * s.pressure_flow_factor(self.pressure) * pen.flow * (1.0 - flow_jitter * rand01(s.seed, k, 1));
            let mut angle = (s.angle_deg + angle_jitter * (2.0 * rand01(s.seed, k, 2) - 1.0)).to_radians() + pen.angle;
            if s.follow_path {
                angle += sample.dir.y.atan2(sample.dir.x);
            }
            let mut screen = sample.pos;
            if position_jitter > 0.0 || s.alternate_offset != 0.0 {
                let r_px = radius * ctx.camera.pixels_per_unit(self.depth_hint(ctx));
                if position_jitter > 0.0 {
                    let offset = s.position_jitter_axis.offset(sample.dir, rand01(s.seed, k, 3), rand01(s.seed, k, 4));
                    screen += offset * position_jitter * 2.0 * r_px;
                }
                screen += s.alternate_shift(k, sample.dir) * r_px;
            }
            let mut dabs = vec![Dab { screen, radius, flow, angle, roundness, hardness: s.hardness }];
            if s.scatter_count > 0 {
                // Particles around the path point; each draws from its own random streams.
                let diameter_px = 2.0 * radius * ctx.camera.pixels_per_unit(self.depth_hint(ctx));
                dabs.clear();
                for i in 0..s.scatter_count {
                    let st = 16 + i * 8;
                    let (a, d) = (rand01(s.seed, k, st) * std::f32::consts::TAU, rand01(s.seed, k, st + 1).sqrt());
                    let mut at = screen + Vec2::new(a.cos(), a.sin()) * d * s.scatter_radius.max(0.0) * diameter_px;
                    at.y += s.scatter_fall.max(0.0) * diameter_px * rand01(s.seed, k, st + 2);
                    dabs.push(Dab {
                        screen: at,
                        radius: radius * (1.0 - s.scatter_size_random.clamp(0.0, 1.0) * rand01(s.seed, k, st + 3)),
                        flow: flow * (1.0 - s.scatter_opacity_random.clamp(0.0, 1.0) * rand01(s.seed, k, st + 4)),
                        angle: angle + (s.scatter_rotation_deg * (2.0 * rand01(s.seed, k, st + 5) - 1.0)).to_radians(),
                        roundness,
                        hardness: s.hardness,
                    });
                }
            }
            // Particle brush: the stamp releases particles that run over the surface; their
            // trails are painted instead of the stamp. Each trail point carries its surface
            // position, so a point hidden from the view is not painted onto what hides it.
            let mut trail_points: Vec<Option<Vec3>> = Vec::new();
            if s.particle_count > 0 {
                let parts = self.parts.as_ref().filter(|p| p.enabled);
                let accept = |t: u32| ctx.mesh.tri_material[t as usize] == ctx.geometry.material_slot && parts.is_none_or(|p|
                    ctx.geometry.triangle_region(t as usize, p.kind).is_some_and(|id| p.parts.contains(&id)));
                let emitter = Dab { screen, radius, flow, angle, roundness: s.roundness, hardness: s.hardness };
                dabs.clear();
                if let Some(hit) = resolve_overlap(&emitter, 0, &cameras[0], ctx.mesh, ctx.bvh, ctx.displaced, s.alignment, false, accept) {
                    for i in 0..s.particle_count.min(crate::particles::MAX_PARTICLES) {
                        for point in crate::particles::trail(ctx.mesh, ctx.bvh, s, hit.center, radius, k, i, accept) {
                            let Some(at) = cameras[0].project(point.pos) else { continue };
                            dabs.push(Dab {
                                screen: at.truncate(),
                                radius: radius * s.particle_size.clamp(0.01, 1.0) * point.size.max(0.01),
                                flow,
                                angle,
                                roundness: s.roundness,
                                hardness: s.hardness,
                            });
                            trail_points.push(Some(point.pos));
                        }
                    }
                }
            }
            for (di, dab) in dabs.iter().enumerate() {
                for (ci, cam) in cameras.iter().enumerate() {
                    let parts = self.parts.as_ref().filter(|p| p.enabled);
                    let accept = |t: u32| ctx.mesh.tri_material[t as usize] == ctx.geometry.material_slot && parts.is_none_or(|p|
                        ctx.geometry.triangle_region(t as usize, p.kind).is_some_and(|id| p.parts.contains(&id)));
                    if let Some(mut st) = resolve_overlap(dab, ci, cam, ctx.mesh, ctx.bvh, ctx.displaced, s.alignment, self.alpha.is_some(), accept) {
                        st.ceiling = ceiling;
                        // A trail point behind other geometry resolves onto the occluder: skip it.
                        if ci == 0 && let Some(Some(p)) = trail_points.get(di) && st.center.distance(*p) > dab.radius * 2.0 {
                            continue;
                        }
                        if ci == 0 {
                            self.last_depth = Some(cam.view_depth(st.center).max(1e-3));
                        }
                        stamps.push(st);
                        stamp_k.push(k);
                    }
                }
            }
        }
        if self.mode == StrokeMode::Smudge {
            let alignment = self.settings.alignment;
            if self.settings.smudge_push {
                return self.push_stamps(ts, ctx, &cameras, &stamps, alignment, false);
            }
            return self.smudge_stamps(ts, ctx, &cameras, &stamps, alignment);
        }
        // Brush-stamp mapping: the order of the dabs decides which image a texel shows, so no
        // stamps are held back for later.
        if self.preview.tiles > 0 && !self.dab_mapping && matches!(self.mode, StrokeMode::Paint | StrokeMode::Erase) {
            let stride = (self.preview.last_tiles / self.preview.tiles).clamp(1, PREVIEW_MAX_STRIDE) as u32;
            if stride > 1 {
                let mut live = Vec::with_capacity(stamps.len() / stride as usize + 1);
                for (st, k) in stamps.into_iter().zip(stamp_k) {
                    if k % stride == 0 { live.push(st) } else { self.preview.deferred.push(st) }
                }
                stamps = live;
            }
        }
        self.apply_stamps(ts, ctx, &cameras, &stamps, self.settings.alignment, true)
    }

    fn apply_stamps(&mut self, ts: &mut TextureSet, ctx: &PaintContext, cameras: &[Camera], stamps: &[Stamp], alignment: Alignment, stencil: bool) -> Result<Vec<usize>, PaintError> {
        if stamps.is_empty() {
            return Ok(Vec::new());
        }
        match stamp_pool() {
            Some(pool) => pool.install(|| self.apply_stamps_here(ts, ctx, cameras, stamps, alignment, stencil)),
            None => self.apply_stamps_here(ts, ctx, cameras, stamps, alignment, stencil),
        }
    }

    fn apply_stamps_here(&mut self, ts: &mut TextureSet, ctx: &PaintContext, cameras: &[Camera], stamps: &[Stamp], alignment: Alignment, stencil: bool) -> Result<Vec<usize>, PaintError> {
        let depth: Vec<Arc<DepthMap>> =
            if alignment == Alignment::Uv { Vec::new() } else { ctx.depth.get_all(ctx.mesh, cameras) };
        let backface_cos = self.settings.backface_culling.then(|| self.settings.backface_angle_deg.to_radians().cos());
        let input = KernelInput {
            mesh: ctx.mesh,
            bvh: ctx.bvh,
            geometry: ctx.geometry,
            alignment,
            cameras,
            depth: &depth,
            backface_cos,
            alpha: self.alpha.as_deref(),
            stencil: self.stencil.as_deref().filter(|_| stencil),
            stencil_uv: self.uv_view.filter(|_| alignment == Alignment::Uv),
            stamp_blend: self.settings.stamps_blending,
        };
        if let Some((st, _)) = &self.stamp
            && st.tiled
            && self.tile_ref.is_none()
            && let Some(first) = stamps.first()
        {
            self.tile_ref = Some((first.uv, (2.0 * first.radius_uv).max(1e-6)));
        }
        let t_bin = std::time::Instant::now();
        let bins = input.bin(stamps);
        profile::add(profile::BIN, t_bin);
        profile::count(0, stamps.len());
        profile::count(1, bins.len());
        if alignment != Alignment::Uv {
            // Cost estimate for the live preview: the tiles a batch touches per stamp.
            let n = stamps.len().max(1);
            self.preview.last_tiles = bins.len() / ((n as f32).sqrt().ceil() as usize);
        }
        let cached = self.raster.enabled;
        if cached {
            let key: RasterKey = (cameras.to_vec(), alignment, backface_cos.map(f32::to_bits), ctx.geometry.resolution, ctx.geometry.material_slot, ctx.mesh as *const Mesh as usize);
            if self.raster.key.as_ref() != Some(&key) {
                self.raster.tiles.clear();
                self.raster.samples = 0;
            }
            self.raster.key = Some(key);
            self.raster.batch += 1;
            let batch = self.raster.batch;
            let t_ras = std::time::Instant::now();
            let mut missing = std::collections::BTreeSet::new();
            for (&t, w) in &bins {
                for &si in &w.stamps {
                    let c = stamps[si as usize].camera;
                    match self.raster.tiles.get_mut(&(t, c)) {
                        Some((_, used)) => *used = batch,
                        None => {
                            missing.insert((t, c));
                        }
                    }
                }
            }
            let built: Vec<((usize, usize), Arc<[TexelSample]>)> =
                missing.into_par_iter().map(|(t, c)| ((t, c), Arc::from(input.tile_samples(t, c)))).collect();
            profile::count(2, built.len());
            for (k, samples) in built {
                self.raster.samples += samples.len();
                self.raster.tiles.insert(k, (samples, batch));
            }
            self.raster.evict();
            profile::add(profile::RASTER, t_ras);
        }
        let raster = &self.raster.tiles;
        let single_stamp = self.stamp.as_ref().filter(|(s, _)| !s.tiled).map(|(s, b)| (s.clone(), b.clone()));
        let dab_mapping = self.dab_mapping;
        let work: Vec<(usize, TileWork, Box<[f32]>, Option<Box<[[f32; 3]]>>, Option<Box<[[f32; 7]]>>)> = bins
            .into_iter()
            .map(|(t, w)| {
                let cov = self.coverage.remove(&t).unwrap_or_else(|| vec![0.0; TILE_TEXELS].into_boxed_slice());
                let acc = single_stamp.as_ref().map(|_| self.stamp_acc.remove(&t).unwrap_or_else(|| vec![[0.0; 3]; TILE_TEXELS].into_boxed_slice()));
                let dab = dab_mapping.then(|| self.dab_acc.remove(&t).unwrap_or_else(|| vec![[0.0; 7]; TILE_TEXELS].into_boxed_slice()));
                (t, w, cov, acc, dab)
            })
            .collect();
        let t_acc = std::time::Instant::now();
        let done: Vec<(usize, Box<[f32]>, Option<Box<[[f32; 3]]>>, Option<Box<[[f32; 7]]>>, bool)> = work
            .into_par_iter()
            .map(|(t, w, mut cov, mut acc, mut dab)| {
                // A stamp's bounding region covers whole triangles, so many touched tiles gain
                // nothing; those need no rewrite, no re-composite and no GPU upload.
                let before = cached.then(|| (cov.clone(), acc.clone()));
                if cached {
                    let per_camera: Vec<Option<&[TexelSample]>> = (0..cameras.len()).map(|c| raster.get(&(t, c)).map(|(s, _)| &s[..])).collect();
                    input.accumulate_visible(&per_camera, stamps, &w.stamps, &mut cov);
                    if let (Some((cfg, bitmap)), Some(acc)) = (&single_stamp, acc.as_mut()) {
                        for &si in &w.stamps {
                            let st = &stamps[si as usize];
                            let Some(samples) = per_camera[st.camera] else { continue };
                            lay_stamp(&input, samples, st, bitmap, cfg, acc);
                        }
                    }
                    if let Some(dab) = dab.as_mut() {
                        for &si in &w.stamps {
                            let st = &stamps[si as usize];
                            let Some(samples) = per_camera[st.camera] else { continue };
                            input.lay_dab(samples, st, dab);
                        }
                    }
                } else {
                    let samples = input.rasterize_tile(t, w.tris.iter().copied());
                    input.accumulate(&samples, stamps, &w.stamps, &mut cov);
                    if let (Some((cfg, bitmap)), Some(acc)) = (&single_stamp, acc.as_mut()) {
                        for &si in &w.stamps {
                            lay_stamp(&input, &samples, &stamps[si as usize], bitmap, cfg, acc);
                        }
                    }
                    if let Some(dab) = dab.as_mut() {
                        for &si in &w.stamps {
                            input.lay_dab(&samples, &stamps[si as usize], dab);
                        }
                    }
                }
                self.restrict_coverage(ctx.geometry, t, &mut cov);
                // The dab image moves with every dab even where the coverage is already full.
                let changed = dab.is_some() || before.is_none_or(|(c, a)| c != cov || a != acc);
                (t, cov, acc, dab, changed)
            })
            .collect();
        profile::add(profile::ACCUM, t_acc);
        let tiles: Vec<usize> = done.iter().filter(|d| d.4).map(|d| d.0).collect();
        profile::count(3, tiles.len());
        for (t, cov, acc, dab, _) in done {
            self.coverage.insert(t, cov);
            if let Some(acc) = acc { self.stamp_acc.insert(t, acc); }
            if let Some(dab) = dab { self.dab_acc.insert(t, dab); }
        }
        let t_wr = std::time::Instant::now();
        let r = self.write(ts, ctx, &tiles);
        profile::add(profile::WRITE, t_wr);
        r
    }

    /// Recompute `tiles` of every target image from snapshot + coverage and store them.
    fn write(&self, ts: &mut TextureSet, ctx: &PaintContext, tiles: &[usize]) -> Result<Vec<usize>, PaintError> {
        let geometry = ctx.geometry;
        let tiles: Vec<usize> =
            tiles.iter().copied().filter(|t| self.coverage.get(t).is_some_and(|c| c.iter().any(|&v| v > 0.0))).collect();
        let opacity = self.settings.stroke_opacity.clamp(0.0, 1.0);
        // Heal's low-pass images are built here, before the tile jobs: building them inside the
        // jobs (a parallel map under `OnceLock::get_or_init`) deadlocks when a worker waiting in
        // that map steals another tile job that then blocks on the same OnceLock.
        if self.mode == StrokeMode::Clone && self.settings.clone_heal && self.images.iter().any(crate::heal::heals) {
            self.heal_low.get_or_init(|| self.heal_low_pass(true));
        }
        let writes: Vec<(ImageKey, usize, Box<[half::f16]>)> = tiles
            .par_iter()
            .flat_map_iter(|&t| {
                let cov = &self.coverage[&t];
                let remap = self.remap(ctx, t, cov);
                self.images.iter().map(move |img| {
                    let source = if img.stamp.is_some() { self.stamp_source(ctx, t, cov) } else { match (&remap, self.mode) {
                        (Remap::Clone(uvs), StrokeMode::Clone) => {
                            let mut values = clone_source_tile(img, uvs);
                            if self.settings.clone_heal && crate::heal::heals(img) {
                                // Built before the tile jobs; the serial fallback never nests rayon here.
                                let low = self.heal_low.get_or_init(|| self.heal_low_pass(false));
                                let k = self.images.iter().position(|i| i.key == img.key).unwrap_or(0);
                                let g = ctx.geometry;
                                let res = g.resolution as f32;
                                let (x0, y0) = ((t as u32 % g.tiles_x) * TILE_SIZE, (t as u32 / g.tiles_x) * TILE_SIZE);
                                crate::heal::heal_tile(img, &low[k], &mut values, uvs, |i| {
                                    [((x0 + i as u32 % TILE_SIZE) as f32 + 0.5) / res, ((y0 + i as u32 / TILE_SIZE) as f32 + 0.5) / res]
                                });
                            }
                            Some(values)
                        }
                        _ if self.dab_mapping && img.texture.is_some() && self.dab_acc.contains_key(&t) => {
                            img.texture.and_then(|id| self.resources.bitmap(id)).map(|bitmap| self.dab_source(img, &bitmap, &self.dab_acc[&t], cov))
                        }
                        _ => img.texture.filter(|_| self.mode == StrokeMode::Paint).map(|id| {
                            let mut values = vec![[0.0; 4]; TILE_TEXELS];
                            if let Some(bitmap) = self.resources.bitmap(id) {
                                // UV sampling needs no surface cache. Object projections reuse the
                                // exact normalized positions, normals and sampler used by fill layers.
                                let geo = (self.projection.mode != ProjectionMode::Uv).then(|| geometry.tile(t));
                                let linearize = img.key.channel().is_some_and(|k| k.is_color());
                                let res = geometry.resolution as f32;
                                let x0 = (t as u32 % geometry.tiles_x) * TILE_SIZE;
                                let y0 = (t as u32 / geometry.tiles_x) * TILE_SIZE;
                                let filter = if img.key.channel() == Some(subcraft_core::ChannelKind::BaseColor) { self.albedo_filter } else { subcraft_image::TextureFilter::Bilinear };
                                let sample = |p: [f32; 2]| if !self.texture_tiling && p.iter().any(|&v| !(0.0..=1.0).contains(&v)) {
                                    [0.0; 4]
                                } else {
                                    bitmap.sample_filtered(p[0], p[1], if self.texture_tiling { Wrap::Repeat } else { Wrap::Clamp }, linearize, filter)
                                };
                                let sc = self.projection.rotation_sin_cos();
                                for (i, out) in values.iter_mut().enumerate() {
                                    if cov[i] <= 0.0 { continue; }
                                    if let Remap::Camera(coords) = &remap {
                                        *out = coords[i].map_or([0.0; 4], |p| sample(self.projection.transform_2d_sc(sc, p)));
                                        continue;
                                    }
                                    let uv = [(x0 + i as u32 % TILE_SIZE) as f32 / res + 0.5 / res,
                                        (y0 + i as u32 / TILE_SIZE) as f32 / res + 0.5 / res];
                                    *out = subcraft_materials::sample::sample_projected_sc(&self.projection, sc, uv,
                                        geo.as_ref().map_or([0.0; 3], |g| g.position(i)),
                                        geo.as_ref().map_or([0.0; 3], |g| g.normal(i)), sample);
                                }
                            }
                            values
                        }),
                    } };
                    (img.key, t, subcraft_image::TiledImage::encode_tile(&img.compute_tile(t, cov, opacity, self.mode, source.as_deref())))
                })
            })
            .collect();
        crate::target::store_encoded(ts, self.layer, writes)?;
        let mut tiles = tiles;
        tiles.sort_unstable();
        Ok(tiles)
    }

    /// Per-texel `[v0, v1, 0, 1]` source of a stamp stroke on tile `t`: the stamps' summed
    /// tangent-space slope (height stamps: height), averaged where stamps overlap beyond weight 1.
    fn stamp_source(&self, ctx: &PaintContext, t: usize, cov: &[f32]) -> Option<Vec<[f32; 4]>> {
        let (cfg, bitmap) = self.stamp.as_ref()?;
        let mut values = vec![[0.0; 4]; TILE_TEXELS];
        if !cfg.tiled {
            let acc = self.stamp_acc.get(&t)?;
            for ((out, a), &c) in values.iter_mut().zip(acc.iter()).zip(cov) {
                if c <= 0.0 || a[2] <= 0.0 { continue; }
                let n = a[2].max(1.0);
                *out = [a[0] / n, a[1] / n, 0.0, 1.0];
            }
            return Some(values);
        }
        let (origin, size) = self.tile_ref?;
        let g = ctx.geometry;
        let res = g.resolution as f32;
        let x0 = (t as u32 % g.tiles_x) * TILE_SIZE;
        let y0 = (t as u32 / g.tiles_x) * TILE_SIZE;
        let angle = self.settings.angle_deg.to_radians();
        for (i, out) in values.iter_mut().enumerate() {
            if cov[i] <= 0.0 { continue; }
            let uv = Vec2::new((x0 + i as u32 % TILE_SIZE) as f32 / res + 0.5 / res, (y0 + i as u32 / TILE_SIZE) as f32 / res + 0.5 / res);
            let p = crate::image_stamp::rotate(uv - origin, -angle) / size + Vec2::splat(0.5);
            *out = match cfg.kind {
                StampKind::Height => [crate::image_stamp::sample_height(bitmap, cfg, p, Wrap::Repeat), 0.0, 0.0, 1.0],
                StampKind::Normal => {
                    let v = crate::image_stamp::to_local(crate::image_stamp::sample_slope(bitmap, cfg, p, Wrap::Repeat), angle);
                    [v.x, -v.y, 0.0, 1.0] // UV space: V down -> tangent space V up
                }
            };
        }
        Some(values)
    }

    /// Brush-stamp material mapping: per texel, the image of `img`'s channel sampled where the
    /// owning dab puts it. Normal maps are turned from the dab's image frame into the texel's
    /// tangent space (the layer's Normal blend then combines them as usual); every other
    /// channel is the plain image value. Texels no dab owns stay transparent.
    fn dab_source(&self, img: &TargetImage, bitmap: &subcraft_image::Bitmap, acc: &[[f32; 7]], cov: &[f32]) -> Vec<[f32; 4]> {
        let channel = img.key.channel();
        let is_normal = channel == Some(subcraft_core::ChannelKind::Normal);
        let linearize = channel.is_some_and(|k| k.is_color());
        let filter = if channel == Some(subcraft_core::ChannelKind::BaseColor) { self.albedo_filter } else { subcraft_image::TextureFilter::Bilinear };
        let mut values = vec![[0.0; 4]; TILE_TEXELS];
        for ((out, a), &c) in values.iter_mut().zip(acc).zip(cov) {
            if c <= 0.0 || a[0] <= 0.0 { continue; }
            if is_normal {
                *out = dab_normal(bitmap, a);
            } else {
                *out = bitmap.sample_filtered(a[1], a[2], Wrap::Clamp, linearize, filter);
            }
        }
        values
    }

    /// Object-space position of covered texel `i` of a tile.
    fn texel_position(&self, ctx: &PaintContext, geo: &subcraft_materials::TileGeometry, i: usize) -> Vec3 {
        let g = ctx.geometry;
        g.bounds.min + Vec3::from(geo.position(i)) * g.max_extent
    }

    /// Heal's low-pass copy of every target image (in parallel only outside the tile jobs).
    fn heal_low_pass(&self, parallel: bool) -> Vec<crate::heal::LowPass> {
        let cells = self.heal_cells.unwrap_or(crate::heal::DEFAULT_CELLS);
        if parallel {
            self.images.par_iter().map(|i| crate::heal::LowPass::new(i, cells)).collect()
        } else {
            self.images.iter().map(|i| crate::heal::LowPass::new(i, cells)).collect()
        }
    }

    fn remap(&self, ctx: &PaintContext, tile: usize, cov: &[f32]) -> Remap {
        if self.mode == StrokeMode::Clone && let Some(offset) = self.uv_clone.and_then(|c| c.offset) {
            // 2D view: every texel copies from the texel `offset` away in texture space.
            let g = ctx.geometry;
            let res = g.resolution as f32;
            let (x0, y0) = ((tile as u32 % g.tiles_x) * TILE_SIZE, (tile as u32 / g.tiles_x) * TILE_SIZE);
            let uvs = (0..TILE_TEXELS).map(|i| {
                if cov[i] <= 0.0 { return None; }
                let uv = Vec2::new((x0 + i as u32 % TILE_SIZE) as f32 + 0.5, (y0 + i as u32 / TILE_SIZE) as f32 + 0.5) / res + offset;
                let inside = (0.0..=1.0).contains(&uv.x) && (0.0..=1.0).contains(&uv.y);
                inside.then_some([uv.x, uv.y])
            }).collect();
            return Remap::Clone(uvs);
        }
        let Some(cam) = self.view_camera.as_ref() else { return Remap::None };
        if self.mode == StrokeMode::Clone {
            let Some(offset) = self.clone.and_then(|c| c.offset) else { return Remap::None };
            let slot = ctx.geometry.material_slot;
            let geo = ctx.geometry.tile(tile);
            let uvs = (0..TILE_TEXELS).map(|i| {
                if cov[i] <= 0.0 { return None; }
                let at = cam.project(self.texel_position(ctx, &geo, i))?;
                let (o, d) = cam.ray(at.truncate() + offset);
                let hit = ctx.cast(o, d, |t| ctx.mesh.tri_material[t as usize] == slot)?;
                let uv = ctx.mesh.interpolate(hit.tri as usize, hit.u, hit.v).uv;
                Some([uv.x, uv.y])
            }).collect();
            return Remap::Clone(uvs);
        }
        if self.camera_projection && self.images.iter().any(|i| i.texture.is_some()) {
            let geo = ctx.geometry.tile(tile);
            let [w, h] = [cam.viewport[0] as f32, cam.viewport[1] as f32];
            let side = w.min(h).max(1.0);
            let coords = (0..TILE_TEXELS).map(|i| {
                if cov[i] <= 0.0 { return None; }
                let at = cam.project(self.texel_position(ctx, &geo, i))?;
                Some([0.5 + (at.x - w * 0.5) / side, 0.5 + (at.y - h * 0.5) / side])
            }).collect();
            return Remap::Camera(coords);
        }
        Remap::None
    }

    /// Smudge: stamp by stamp, pick up what is under the brush and drag it along. Works on live
    /// copies of the target images, so a stamp sees what earlier stamps left.
    fn smudge_stamps(&mut self, ts: &mut TextureSet, ctx: &PaintContext, cameras: &[Camera], stamps: &[Stamp], alignment: Alignment) -> Result<Vec<usize>, PaintError> {
        if stamps.is_empty() {
            return Ok(Vec::new());
        }
        if self.work.is_empty() {
            self.work = self.images.iter().map(|i| i.snapshot.clone()).collect();
        }
        // One carried colour per stroke copy (symmetry) and image: shared, the paint picked up on
        // one side of the mirror was deposited on the other.
        let images = self.images.len();
        if self.carried.len() != images * cameras.len().max(1) {
            self.carried = vec![None; images * cameras.len().max(1)];
        }
        let depth: Vec<Arc<DepthMap>> =
            if alignment == Alignment::Uv { Vec::new() } else { ctx.depth.get_all(ctx.mesh, cameras) };
        let backface_cos = self.settings.backface_culling.then(|| self.settings.backface_angle_deg.to_radians().cos());
        let input = KernelInput {
            mesh: ctx.mesh, bvh: ctx.bvh, geometry: ctx.geometry, alignment, cameras, depth: &depth, backface_cos,
            alpha: self.alpha.as_deref(), stencil: None, stencil_uv: None,
            stamp_blend: self.settings.stamps_blending,
        };
        let mut changed = std::collections::BTreeSet::new();
        let (carry, strength, material, falloff) = (self.settings.smudge_carry.clamp(0.0, 1.0), self.settings.smudge_strength.clamp(0.0, 1.0),
            self.settings.smudge_material.clamp(0.0, 1.0), self.settings.smudge_falloff.clamp(0.25, 8.0));
        for st in stamps {
            let footprints: Vec<(usize, Vec<f32>)> = input
                .bin(std::slice::from_ref(st))
                .into_iter()
                .map(|(t, w)| {
                    let samples = input.rasterize_tile(t, w.tris.iter().copied());
                    let mut fp = input.footprints(&samples, st);
                    self.restrict_coverage(ctx.geometry, t, &mut fp);
                    if falloff != 1.0 {
                        fp.iter_mut().for_each(|v| *v = v.powf(falloff));
                    }
                    (t, fp)
                })
                .filter(|(_, fp)| fp.iter().any(|&v| v > 0.0))
                .collect();
            if footprints.is_empty() {
                continue;
            }
            // Pick up: footprint-weighted mean of the live paint, premultiplied by alpha.
            let mut pickup = vec![[0.0f32; 4]; self.images.len()];
            let mut weight = 0.0f32;
            for (t, fp) in &footprints {
                for (k, img) in self.images.iter().enumerate() {
                    let comps = img.snapshot.comps();
                    let mut buf = vec![0.0f32; TILE_TEXELS * comps];
                    self.work[k].read_tile(*t, &mut buf);
                    for (px, &w) in buf.chunks_exact(comps).zip(fp) {
                        if w <= 0.0 { continue; }
                        let a = if img.has_alpha { px[img.value_comps] } else { 1.0 };
                        for j in 0..img.value_comps { pickup[k][j] += px[j] * a * w; }
                        pickup[k][3] += a * w;
                    }
                }
                weight += fp.iter().sum::<f32>();
            }
            if weight <= 1e-6 { continue; }
            for (k, p) in pickup.iter_mut().enumerate() {
                for v in p.iter_mut() { *v /= weight; }
                let slot = st.camera * images + k;
                self.carried[slot] = Some(match self.carried[slot] {
                    None => *p,
                    Some(c) => std::array::from_fn(|j| c[j] * carry + p[j] * (1.0 - carry)),
                });
                if material > 0.0 {
                    // Smudge with material: the brush paint (opaque) mixes into what is carried.
                    let c = self.carried[slot].as_mut().expect("set above");
                    let v = self.images[k].value;
                    for j in 0..3 { c[j] += (v[j] - c[j]) * material; }
                    c[3] += (1.0 - c[3]) * material;
                }
            }
            // Deposit the carried paint, weighted by the footprint.
            let mut writes = Vec::new();
            for (t, fp) in &footprints {
                for (k, img) in self.images.iter().enumerate() {
                    let c = self.carried[st.camera * images + k].expect("set above");
                    let comps = img.snapshot.comps();
                    let n = img.value_comps;
                    let mut buf = vec![0.0f32; TILE_TEXELS * comps];
                    self.work[k].read_tile(*t, &mut buf);
                    for (px, &w) in buf.chunks_exact_mut(comps).zip(fp) {
                        let s = (w * st.flow * strength).clamp(0.0, 1.0);
                        if s <= 0.0 { continue; }
                        if img.has_alpha {
                            let a0 = px[n];
                            let a = a0 + (c[3] - a0) * s;
                            if a > 1e-6 {
                                for j in 0..n { px[j] = (px[j] * a0 + (c[j] - px[j] * a0) * s) / a; }
                            }
                            // Alpha lock: the smudged colour, the coverage the texel had.
                            px[n] = if img.alpha_lock { a0 } else { a };
                            if img.key.channel() == Some(subcraft_core::ChannelKind::Normal) && a > 1e-6 {
                                let unit = subcraft_core::normal::encode(subcraft_core::normal::decode([px[0], px[1], px[2]]));
                                px[..3].copy_from_slice(&unit);
                            }
                        } else {
                            px[0] += (c[0] - px[0]) * s;
                        }
                    }
                    self.work[k].write_tile(*t, &buf);
                    writes.push((img.key, *t, buf));
                }
                changed.insert(*t);
            }
            store(ts, self.layer, &writes)?;
        }
        Ok(changed.into_iter().collect())
    }

    /// Push smudge (liquify): each texel under the stamp takes the paint from where the brush
    /// motion since the previous stamp says it came from (see [`crate::push`]). `flat`: a 2D-view
    /// stroke, whose motion is the UV move itself; 3D strokes map the surface move into each
    /// texel's triangle, so the push follows the surface across UV seams and symmetry copies.
    fn push_stamps(&mut self, ts: &mut TextureSet, ctx: &PaintContext, cameras: &[Camera], stamps: &[Stamp], alignment: Alignment, flat: bool) -> Result<Vec<usize>, PaintError> {
        if stamps.is_empty() {
            return Ok(Vec::new());
        }
        if self.work.is_empty() {
            self.work = self.images.iter().map(|i| i.snapshot.clone()).collect();
        }
        let depth: Vec<Arc<DepthMap>> =
            if alignment == Alignment::Uv { Vec::new() } else { ctx.depth.get_all(ctx.mesh, cameras) };
        let backface_cos = self.settings.backface_culling.then(|| self.settings.backface_angle_deg.to_radians().cos());
        let input = KernelInput {
            mesh: ctx.mesh, bvh: ctx.bvh, geometry: ctx.geometry, alignment, cameras, depth: &depth, backface_cos,
            alpha: self.alpha.as_deref(), stencil: None, stencil_uv: None,
            stamp_blend: self.settings.stamps_blending,
        };
        let res = ctx.geometry.resolution as f32;
        let strength = self.settings.smudge_strength.clamp(0.0, 1.0);
        let falloff = self.settings.smudge_falloff.clamp(0.25, 8.0);
        let mut gradients: HashMap<u32, Option<(Vec3, Vec3)>> = HashMap::new();
        let mut changed = std::collections::BTreeSet::new();
        for st in stamps {
            if self.push_prev.len() <= st.camera {
                self.push_prev.resize(st.camera + 1, None);
            }
            let prev = self.push_prev[st.camera].replace((st.center, st.uv));
            let Some((prev_center, prev_uv)) = prev else { continue };
            let (d3, duv) = (st.center - prev_center, st.uv - prev_uv);
            // A jump (a new stroke segment, another island) is not a push.
            let jumped = if flat { duv.length() > 4.0 * st.radius_uv.max(1e-6) } else { d3.length() > 4.0 * st.radius.max(1e-6) };
            if jumped || (duv.length_squared() == 0.0 && d3.length_squared() == 0.0) {
                continue;
            }
            let mut field = self.push_field.take().unwrap_or_else(|| crate::push::Field::new(ctx.geometry.resolution));
            let mut writes = Vec::new();
            for (t, w) in input.bin(std::slice::from_ref(st)) {
                let samples = input.rasterize_tile(t, w.tris.iter().copied());
                let mut fp = input.footprints(&samples, st);
                self.restrict_coverage(ctx.geometry, t, &mut fp);
                if !fp.iter().any(|&v| v > 0.0) {
                    continue;
                }
                // This stamp's move per texel (in texels); the first triangle covering a texel decides.
                let mut moves: Vec<Option<(Vec2, Vec2)>> = vec![None; TILE_TEXELS];
                for s in &samples {
                    let i = s.idx as usize;
                    let k = fp[i].powf(falloff) * st.flow * strength * crate::push::PUSH_SPEED;
                    if k <= 0.0 || moves[i].is_some() {
                        continue;
                    }
                    let motion = if flat {
                        duv
                    } else {
                        match *gradients.entry(s.tri).or_insert_with(|| crate::push::uv_gradient(ctx.mesh, s.tri as usize)) {
                            Some(g) => crate::push::uv_motion(g, d3),
                            None => continue,
                        }
                    };
                    moves[i] = Some((s.uv * res, motion * k * res));
                }
                // Compose with the moves so far: the paint now at `p` came from `p - v`, whose paint
                // came from `p - v - D(p - v)`.
                let composed: Vec<(usize, Vec2)> = moves
                    .iter()
                    .enumerate()
                    .filter_map(|(i, m)| m.map(|(p, v)| (i, v + field.sample(p - v))))
                    .collect();
                field.set(t, &composed);
                for (k, img) in self.images.iter().enumerate() {
                    let comps = img.snapshot.comps();
                    let n = img.value_comps;
                    let mut buf = vec![0.0f32; TILE_TEXELS * comps];
                    self.work[k].read_tile(t, &mut buf);
                    for &(i, offset) in &composed {
                        let Some((p, _)) = moves[i] else { continue };
                        let src = p - offset;
                        let v = crate::push::sample(&img.snapshot, src.x, src.y, n, img.has_alpha);
                        let px = &mut buf[i * comps..(i + 1) * comps];
                        // Alpha lock: values move only where there is colour to move, coverage stays.
                        if !(img.alpha_lock && img.has_alpha && v[n] <= 0.0) { px[..n].copy_from_slice(&v[..n]); }
                        if img.has_alpha {
                            if !img.alpha_lock { px[n] = v[n]; }
                            if img.key.channel() == Some(subcraft_core::ChannelKind::Normal) && v[n] > 1e-6 {
                                let unit = subcraft_core::normal::encode(subcraft_core::normal::decode([px[0], px[1], px[2]]));
                                px[..3].copy_from_slice(&unit);
                            }
                        }
                    }
                    self.work[k].write_tile(t, &buf);
                    writes.push((img.key, t, buf));
                }
                changed.insert(t);
            }
            self.push_field = Some(field);
            store(ts, self.layer, &writes)?;
        }
        Ok(changed.into_iter().collect())
    }

    /// Fill the triangle / mesh element / UV island under `screen` at full coverage (scaled by
    /// stroke opacity). Only triangles of the painted texture set are filled.
    pub fn polygon_fill(&mut self, ts: &mut TextureSet, ctx: &PaintContext, screen: Vec2, mode: PolygonFillMode) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        let (o, d) = ctx.camera.ray(screen);
        let Some(hit) = ctx.cast(o, d, |_| true) else { return Ok(Vec::new()) };
        self.fill_from(ts, ctx, hit.tri, mode)
    }

    /// [`Stroke::polygon_fill`] from the 2D view: the triangle whose UV footprint contains `uv`.
    pub fn polygon_fill_uv(&mut self, ts: &mut TextureSet, ctx: &PaintContext, uv: Vec2, mode: PolygonFillMode) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        match triangle_at_uv(ctx.mesh, ctx.geometry, uv) {
            Some(tri) => self.fill_from(ts, ctx, tri, mode),
            None => Ok(Vec::new()),
        }
    }

    /// Fill everything a screen box `[a, b]` (pixels) touches, grown to `mode`'s elements.
    /// `visible_only` skips back faces and occluded triangles (see
    /// [`crate::select::triangles_in_screen_box`]).
    pub fn polygon_fill_box(&mut self, ts: &mut TextureSet, ctx: &PaintContext, a: Vec2, b: Vec2, mode: PolygonFillMode, visible_only: bool) -> Result<Vec<usize>, PaintError> {
        self.polygon_fill_box_hit(ts, ctx, a, b, mode, visible_only, PolygonHitTest::Intersection)
    }

    /// [`Stroke::polygon_fill_box`] with Painter's hit test: `ContainedCenter` keeps only the
    /// elements whose centre is inside the box.
    #[allow(clippy::too_many_arguments)]
    pub fn polygon_fill_box_hit(&mut self, ts: &mut TextureSet, ctx: &PaintContext, a: Vec2, b: Vec2, mode: PolygonFillMode, visible_only: bool, hit: PolygonHitTest) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        let seeds = crate::select::triangles_in_screen_box(ctx.mesh, ctx.bvh, ctx.camera, ctx.geometry.material_slot, a, b, visible_only);
        let mut tris = crate::select::grow(ctx.mesh, ctx.geometry, &seeds, mode);
        if hit == PolygonHitTest::ContainedCenter {
            tris = crate::select::keep_contained(ctx.mesh, ctx.geometry, &tris, mode, a, b, |m| crate::select::screen_centre(ctx.mesh, ctx.camera, m));
        }
        self.fill_triangles(ts, ctx, &tris)
    }

    /// Polygon Fill's blending mode: how the fill combines with what the layer holds (Normal
    /// replaces, as strokes do).
    pub fn set_fill_blend(&mut self, mode: subcraft_doc::BlendMode) {
        // Normal keeps each channel's own blending mode (the brush material's channel rows).
        if mode == subcraft_doc::BlendMode::Normal {
            return;
        }
        for img in &mut self.images {
            img.blend = mode;
        }
    }

    /// Fill the polygon loop a drag from `a` to `b` (pixels) picks, grown to `mode`'s elements
    /// (see [`crate::select::loop_triangles`]).
    #[allow(clippy::too_many_arguments)]
    pub fn polygon_fill_loop(&mut self, ts: &mut TextureSet, ctx: &PaintContext, a: Vec2, b: Vec2, mode: PolygonFillMode, partial: bool, both_sides: bool) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        let seeds = crate::select::loop_triangles(ctx.mesh, ctx.bvh, ctx.geometry, ctx.camera, a, b, partial, both_sides);
        let tris = crate::select::grow(ctx.mesh, ctx.geometry, &seeds, mode);
        self.fill_triangles(ts, ctx, &tris)
    }

    /// [`Stroke::polygon_fill_box`] from the 2D view: a box in UV space.
    pub fn polygon_fill_uv_box(&mut self, ts: &mut TextureSet, ctx: &PaintContext, a: Vec2, b: Vec2, mode: PolygonFillMode) -> Result<Vec<usize>, PaintError> {
        self.polygon_fill_uv_box_hit(ts, ctx, a, b, mode, PolygonHitTest::Intersection)
    }

    /// [`Stroke::polygon_fill_uv_box`] with Painter's hit test (centres in UV space).
    pub fn polygon_fill_uv_box_hit(&mut self, ts: &mut TextureSet, ctx: &PaintContext, a: Vec2, b: Vec2, mode: PolygonFillMode, hit: PolygonHitTest) -> Result<Vec<usize>, PaintError> {
        self.check(ts, ctx)?;
        let seeds = crate::select::triangles_in_uv_box(ctx.mesh, ctx.geometry.material_slot, a, b);
        let mut tris = crate::select::grow(ctx.mesh, ctx.geometry, &seeds, mode);
        if hit == PolygonHitTest::ContainedCenter {
            tris = crate::select::keep_contained(ctx.mesh, ctx.geometry, &tris, mode, a, b, |m| crate::select::uv_centre(ctx.mesh, m));
        }
        self.fill_triangles(ts, ctx, &tris)
    }

    fn fill_from(&mut self, ts: &mut TextureSet, ctx: &PaintContext, hit_tri: u32, mode: PolygonFillMode) -> Result<Vec<usize>, PaintError> {
        if ctx.mesh.tri_material[hit_tri as usize] != ctx.geometry.material_slot {
            return Ok(Vec::new());
        }
        let tris = crate::select::grow(ctx.mesh, ctx.geometry, &[hit_tri], mode);
        self.fill_triangles(ts, ctx, &tris)
    }

    /// Fill `tris` (of the painted texture set) at full coverage, scaled by stroke opacity.
    fn fill_triangles(&mut self, ts: &mut TextureSet, ctx: &PaintContext, tris: &[u32]) -> Result<Vec<usize>, PaintError> {
        if tris.is_empty() {
            return Ok(Vec::new());
        }
        let mesh = ctx.mesh;
        let input = KernelInput {
            mesh,
            bvh: ctx.bvh,
            geometry: ctx.geometry,
            alignment: self.settings.alignment,
            cameras: &[],
            depth: &[],
            backface_cos: None,
            alpha: None,
            stencil: None,
            stencil_uv: None,
            stamp_blend: Default::default(),
        };
        let mut bins: std::collections::BTreeMap<usize, Vec<u32>> = std::collections::BTreeMap::new();
        for &t in tris {
            for tile in input.triangle_tiles(t) {
                bins.entry(tile).or_default().push(t);
            }
        }
        let work: Vec<(usize, Vec<u32>, Box<[f32]>)> = bins
            .into_iter()
            .map(|(t, tr)| (t, tr, self.coverage.remove(&t).unwrap_or_else(|| vec![0.0; TILE_TEXELS].into_boxed_slice())))
            .collect();
        let done: Vec<(usize, Box<[f32]>)> = work
            .into_par_iter()
            .map(|(t, tr, mut cov)| {
                for s in input.rasterize_tile(t, tr) {
                    cov[s.idx as usize] = 1.0;
                }
                self.restrict_coverage(ctx.geometry, t, &mut cov);
                (t, cov)
            })
            .collect();
        let tiles: Vec<usize> = done.iter().map(|(t, _)| *t).collect();
        self.coverage.extend(done);
        self.write(ts, ctx, &tiles)
    }

    fn restrict_coverage(&self, geometry: &TextureSetGeometry, tile: usize, cov: &mut [f32]) {
        if let Some(parts) = self.parts.as_ref().filter(|p| p.enabled) {
            let geo = geometry.tile(tile);
            for (i, c) in cov.iter_mut().enumerate() {
                *c *= parts.factor(geo.region(i, parts.kind));
            }
        }
        if let Some(mask) = self.quick_mask.as_ref().filter(|m| m.width() == geometry.resolution && m.height() == geometry.resolution && tile < m.tile_count()) {
            let comps = mask.comps();
            let mut buf = vec![0.0f32; TILE_TEXELS * comps];
            mask.read_tile(tile, &mut buf);
            for (c, px) in cov.iter_mut().zip(buf.chunks_exact(comps)) {
                *c *= px[0].clamp(0.0, 1.0);
            }
        }
    }
}

/// Add one stamp's image contribution to a tile's accumulator.
fn lay_stamp(input: &KernelInput, samples: &[TexelSample], st: &Stamp, image: &subcraft_image::Bitmap, cfg: &ImageStamp, acc: &mut [[f32; 3]]) {
    for (slot, v) in acc.iter_mut().zip(input.stamp_values(samples, st, image, cfg)) {
        let w = v[0] * st.flow;
        if w <= 0.0 { continue; }
        slot[0] += w * v[1];
        slot[1] += w * v[2];
        slot[2] += w;
    }
}

/// Encoded tangent-space normal (`[x, y, z, alpha]`, 0..1 form) of a dab-mapped normal map at
/// the texel described by `slot` ([`KernelInput::lay_dab`]): the map's slope in its own frame
/// (x right, y up) is carried into tangent space through the slot's two axis images.
pub(crate) fn dab_normal(bitmap: &subcraft_image::Bitmap, slot: &[f32; 7]) -> [f32; 4] {
    let t = bitmap.sample(slot[1], slot[2], Wrap::Clamp, false);
    let n = subcraft_core::normal::decode([t[0], t[1], t[2]]);
    let nz = n.z.max(0.05);
    let (sx, sy) = (n.x / nz, n.y / nz);
    let v = Vec2::new(slot[3], slot[4]) * sx + Vec2::new(slot[5], slot[6]) * sy;
    let e = subcraft_core::normal::encode(subcraft_core::normal::from_slope(v.x, v.y));
    [e[0], e[1], e[2], t[3]]
}

/// Bilinear sample of a paint image at `uv` as straight `[value..., alpha]` (alpha 1 without one).
fn sample_image(img: &TargetImage, uv: [f32; 2]) -> [f32; 4] {
    let (w, h) = (img.snapshot.width(), img.snapshot.height());
    let x = (uv[0] * w as f32 - 0.5).clamp(0.0, w as f32 - 1.0);
    let y = (uv[1] * h as f32 - 0.5).clamp(0.0, h as f32 - 1.0);
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let n = img.value_comps;
    let mut pm = [0.0f32; 4];
    for (xx, yy, wt) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x1, y0, fx * (1.0 - fy)), (x0, y1, (1.0 - fx) * fy), (x1, y1, fx * fy)] {
        let px = img.snapshot.get(xx, yy);
        let a = if img.has_alpha { px[n] } else { 1.0 };
        for j in 0..n { pm[j] += px[j] * a * wt; }
        pm[3] += a * wt;
    }
    let a = pm[3];
    let mut out = [0.0, 0.0, 0.0, a];
    if a > 1e-6 { for j in 0..n { out[j] = pm[j] / a; } }
    out
}

/// Source colors for a clone stroke: the pre-stroke paint at each texel's source point.
fn clone_source_tile(img: &TargetImage, uvs: &[Option<[f32; 2]>]) -> Vec<[f32; 4]> {
    uvs.iter().map(|uv| uv.map_or([0.0; 4], |uv| sample_image(img, uv))).collect()
}

/// Brush radius in UV units for a 2D stroke. Object size: the 3D brush size at the texture
/// set's average texel density (`uv_per_unit`), so a stroke covers the same texels in both
/// views. Texture size: a percentage of the texture. Viewport size: a percentage of the 2D
/// view's height, so the brush keeps its size on screen whatever the 2D zoom; without a view
/// it falls back to the object size.
pub fn uv_brush_radius(settings: &BrushSettings, diagonal: f32, uv_per_unit: f32, view: Option<UvView>) -> f32 {
    if settings.size_space == SizeSpace::Viewport
        && let Some(v) = view.filter(|v| v.side.is_finite() && v.side > 0.0 && v.viewport[1] > 0)
    {
        return settings.size.max(0.0) * 0.01 * 0.5 * v.viewport[1] as f32 / v.side;
    }
    let c = SizeContext { diagonal, pixels_per_unit: 0.0, viewport_height: 0.0, uv_per_unit };
    settings.radius_in(&c) * uv_per_unit
}

/// Average UV units per object unit over a material slot's triangles (square root of the UV to
/// surface area ratio). Falls back to one texture width per bounding-box diagonal.
pub fn uv_per_unit(mesh: &Mesh, slot: u32) -> f32 {
    let (mut world, mut uv) = (0.0f64, 0.0f64);
    for t in mesh.material_triangles(slot) {
        let p = mesh.tri_positions(t);
        let q = mesh.tri_uvs(t);
        world += (p[1] - p[0]).cross(p[2] - p[0]).length() as f64;
        uv += (q[1] - q[0]).perp_dot(q[2] - q[0]).abs() as f64;
    }
    if world > 1e-20 && uv > 1e-20 {
        (uv / world).sqrt() as f32
    } else {
        1.0 / mesh.bounds.diagonal().max(1e-6)
    }
}

/// Barycentric weights (of vertices 1 and 2) of texture position `uv` in triangle `t`, with the
/// triangle's UVs wrapped to the 0-1 tile like [`triangle_at_uv`] does.
fn uv_barycentric(mesh: &Mesh, t: u32, uv: Vec2) -> Option<(f32, f32)> {
    let (q, _) = subcraft_mesh::uv_raster::wrap_to_tile(mesh.tri_uvs(t as usize));
    let (e0, e1, w) = (q[1] - q[0], q[2] - q[0], uv - q[0]);
    let d = e0.perp_dot(e1);
    (d.abs() >= 1e-14).then(|| (w.perp_dot(e1) / d, e0.perp_dot(w) / d))
}

/// Texture position of the surface point at barycentrics `(u, v)` of triangle `t` (wrapped to
/// the 0-1 tile).
fn uv_at(mesh: &Mesh, t: u32, u: f32, v: f32) -> Vec2 {
    let (q, _) = subcraft_mesh::uv_raster::wrap_to_tile(mesh.tri_uvs(t as usize));
    q[0] * (1.0 - u - v) + q[1] * u + q[2] * v
}

/// Symmetry for 2D-view strokes: the texture positions where the copies of a dab at `uv` land.
/// The dab's surface point is mirrored (and turned, for radial symmetry) in object space with
/// the same planes as a 3D stroke, then brought back to the nearest surface point of the same
/// texture set, whose UV is the copy's position. Copies that find no surface nearby (within 5 %
/// of the model size) or land on the dab itself are left out.
pub fn uv_symmetry_copies(ctx: &PaintContext, options: &StrokeOptions, uv: Vec2) -> Vec<Vec2> {
    uv_symmetry_copies_indexed(ctx, options, uv).into_iter().map(|(_, c)| c).collect()
}

/// How many stroke copies (the stroke itself included) a 2D-view stroke carries smudge paint
/// for: every symmetry copy, whether or not it lands on the surface in a given segment.
pub fn uv_copy_count(options: &StrokeOptions) -> usize {
    (options.copies() as usize).max(1)
}

/// [`uv_symmetry_copies`] with the number of the symmetry copy each one is (1.., in the order of
/// [`StrokeOptions::symmetry_points`]; 0 is the stroke itself).
fn uv_symmetry_copies_indexed(ctx: &PaintContext, options: &StrokeOptions, uv: Vec2) -> Vec<(usize, Vec2)> {
    let mesh = ctx.mesh;
    let Some(t) = triangle_at_uv(mesh, ctx.geometry, uv) else { return Vec::new() };
    let Some((u, v)) = uv_barycentric(mesh, t, uv) else { return Vec::new() };
    let p = mesh.interpolate(t as usize, u, v).position;
    let points = options.symmetry_points(mesh.bounds.center(), p);
    let slot = ctx.geometry.material_slot;
    let reach = (mesh.bounds.diagonal() * 0.05).max(1e-6);
    let min_gap = 0.5 / ctx.geometry.resolution.max(1) as f32;
    points.iter().enumerate().skip(1).filter_map(|(i, &q)| {
        let hit = ctx.bvh.closest_point(q, reach, |tri| mesh.tri_material[tri as usize] == slot)?;
        let c = uv_at(mesh, hit.tri, hit.u, hit.v);
        (c.is_finite() && (c - uv).length() > min_gap).then_some((i, c))
    }).collect()
}

/// Triangle of the geometry's material slot whose (tile-wrapped) UV triangle contains `uv`.
pub fn triangle_at_uv(mesh: &Mesh, geometry: &TextureSetGeometry, uv: Vec2) -> Option<u32> {
    if !uv.is_finite() || uv.min_element() < 0.0 || uv.max_element() >= 1.0 {
        return None;
    }
    let texel = (uv * geometry.resolution as f32).as_uvec2();
    let tile = (texel.y / TILE_SIZE * geometry.tiles_x + texel.x / TILE_SIZE) as usize;
    let mut best: Option<(f32, u32)> = None;
    for &t in geometry.tile_triangles(tile) {
        if mesh.tri_material[t as usize] != geometry.material_slot {
            continue;
        }
        let (q, _) = subcraft_mesh::uv_raster::wrap_to_tile(mesh.tri_uvs(t as usize));
        let (e0, e1, w) = (q[1] - q[0], q[2] - q[0], uv - q[0]);
        let d = e0.perp_dot(e1);
        if d.abs() < 1e-14 {
            continue;
        }
        let (b1, b2) = (w.perp_dot(e1) / d, e0.perp_dot(w) / d);
        // Distance outside the triangle in barycentric units (0 = inside); the nearest wins so
        // clicks on a shared edge still pick a triangle.
        let outside = (-b1).max(0.0) + (-b2).max(0.0) + (b1 + b2 - 1.0).max(0.0);
        if outside < 1e-4 && best.is_none_or(|b| outside < b.0) {
            best = Some((outside, t));
        }
    }
    best.map(|b| b.1)
}

/// The threads that stamp: their own pool at normal priority. A stroke changes tiles on every
/// frame, and on a deep layer stack the compositor's threads are then busy re-blending them;
/// sharing the cores evenly made each stamp (which the user is waiting on) take several times
/// longer than on an idle machine. The compositor's threads run below normal priority on Windows
/// (see `subcraft_compositor::worker`), so the stamps still come first. They used to run above
/// normal, which also put them ahead of every other program on the PC (issue #628). Results do
/// not depend on it. `None` if the pool could not be created (stamping then runs on the caller's
/// pool as before).
fn stamp_pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("stamp-{i}"))
            .build()
            .map_err(|e| log::warn!("stamp pool: {e}"))
            .ok()
    })
    .as_ref()
}

/// Wall-clock nanoseconds spent in each stage of the stamp pipeline since the last
/// [`profile::take`]; read by the benchmarks. Costs one `Instant::now` per stage per call.
pub mod profile {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;
    pub const BIN: usize = 0;
    pub const RASTER: usize = 1;
    pub const ACCUM: usize = 2;
    pub const WRITE: usize = 3;
    pub const NAMES: [&str; 4] = ["bin", "raster", "accumulate", "write"];
    static NS: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
    pub(super) fn add(stage: usize, since: Instant) {
        NS[stage].fetch_add(since.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    /// Milliseconds per stage, resetting the counters.
    pub fn take() -> [f64; 4] {
        std::array::from_fn(|i| NS[i].swap(0, Ordering::Relaxed) as f64 / 1e6)
    }
    pub const COUNT_NAMES: [&str; 4] = ["stamps", "tiles binned", "tiles rasterized", "tiles changed"];
    static COUNTS: [AtomicU64; 4] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
    pub(super) fn count(what: usize, n: usize) {
        COUNTS[what].fetch_add(n as u64, Ordering::Relaxed);
    }
    /// Work counts since the last call (see [`COUNT_NAMES`]), resetting them.
    pub fn take_counts() -> [u64; 4] {
        std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed))
    }
}
