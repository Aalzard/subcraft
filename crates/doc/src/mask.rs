//! Masks: a paintable grayscale base plus an ordered effect stack.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use subcraft_core::{EffectId, MeshMapKind};
use subcraft_image::TiledImage;

use crate::blend::BlendMode;
use crate::fill::{ProceduralParams, Projection};

/// Levels remap (Painter's Levels effect). The five values are the RGB (or grayscale) levels;
/// `rgb` holds separate R, G, B levels applied after them (Painter's per-component values; a
/// mask has one component and ignores them).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Levels {
    pub in_low: f32,
    pub in_high: f32,
    pub gamma: f32,
    pub out_low: f32,
    pub out_high: f32,
    /// Per-component levels, `None` when all three are the identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rgb: Option<[LevelsRange; 3]>,
    /// Keep the input between the input handles (Painter's Clamp). Off, values outside them
    /// extend the line (HDR data).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub clamp: bool,
}

fn yes() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}

/// One set of level handles: input low / high, gamma, output low / high.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct LevelsRange {
    pub in_low: f32,
    pub in_high: f32,
    pub gamma: f32,
    pub out_low: f32,
    pub out_high: f32,
}

impl Default for LevelsRange {
    fn default() -> Self {
        Self { in_low: 0.0, in_high: 1.0, gamma: 1.0, out_low: 0.0, out_high: 1.0 }
    }
}

impl LevelsRange {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    /// Remap one value. Clamped, the result stays between the output handles.
    pub fn apply(&self, v: f32, clamp: bool) -> f32 {
        let t = (v - self.in_low) / (self.in_high - self.in_low).max(1e-6);
        let g = 1.0 / self.gamma.max(1e-3);
        let t = if clamp { t.clamp(0.0, 1.0).powf(g) } else if t >= 0.0 { t.powf(g) } else { -(-t).powf(g) };
        self.out_low + t * (self.out_high - self.out_low)
    }

    pub fn valid(&self) -> bool {
        [self.in_low, self.in_high, self.gamma, self.out_low, self.out_high].iter().all(|v| v.is_finite()) && self.gamma > 0.0
    }

    /// Input value Painter's midtone handle sits at: the one that maps to the middle of the
    /// output. It follows the input handles when they move (gamma stays).
    pub fn midtone(&self) -> f32 {
        self.in_low + (self.in_high - self.in_low) * 0.5f32.powf(self.gamma.max(1e-3))
    }

    /// Put the midtone handle at input value `v` (between the input handles): sets the gamma,
    /// kept in the Gamma slider's range.
    pub fn set_midtone(&mut self, v: f32) {
        let span = self.in_high - self.in_low;
        if !v.is_finite() || span.abs() < 1e-4 {
            return;
        }
        let t = ((v - self.in_low) / span).clamp(0.001, 0.999);
        self.gamma = (t.ln() / 0.5f32.ln()).clamp(LEVELS_GAMMA_MIN, LEVELS_GAMMA_MAX);
    }

    /// Where a handle sits, 0-1.
    pub fn handle(&self, h: LevelsHandle) -> f32 {
        match h {
            LevelsHandle::InLow => self.in_low,
            LevelsHandle::Midtone => self.midtone(),
            LevelsHandle::InHigh => self.in_high,
            LevelsHandle::OutLow => self.out_low,
            LevelsHandle::OutHigh => self.out_high,
        }
    }

    /// Drag a handle to `v` (0-1). The input handles keep their order with a small gap and the
    /// midtone stays between them; the output handles may cross (an inverted ramp).
    pub fn drag(&mut self, h: LevelsHandle, v: f32) {
        if !v.is_finite() {
            return;
        }
        let v = v.clamp(0.0, 1.0);
        const GAP: f32 = 0.01;
        match h {
            LevelsHandle::InLow => self.in_low = v.min(self.in_high - GAP).max(0.0),
            LevelsHandle::InHigh => self.in_high = v.max(self.in_low + GAP).min(1.0),
            LevelsHandle::Midtone => self.set_midtone(v),
            LevelsHandle::OutLow => self.out_low = v,
            LevelsHandle::OutHigh => self.out_high = v,
        }
    }

    /// The handle a press at `v` grabs: the closest of `handles` within `tolerance`. Two
    /// handles on the same spot: the one on the side of the press, so both stay reachable.
    pub fn grab(&self, handles: &[LevelsHandle], v: f32, tolerance: f32) -> Option<LevelsHandle> {
        let mut best: Option<(LevelsHandle, f32)> = None;
        for &h in handles {
            let at = self.handle(h);
            let d = (at - v).abs();
            if d > tolerance {
                continue;
            }
            let better = match best {
                None => true,
                Some((b, bd)) if (d - bd).abs() < 1e-6 => {
                    // Tie: a press left of the spot takes the lower handle, right of it the upper.
                    let lower = |x: LevelsHandle| matches!(x, LevelsHandle::InLow | LevelsHandle::OutLow);
                    let upper = |x: LevelsHandle| matches!(x, LevelsHandle::InHigh | LevelsHandle::OutHigh);
                    (v < at && lower(h) && !lower(b)) || (v > at && upper(h) && !upper(b))
                }
                Some((_, bd)) => d < bd,
            };
            if better {
                best = Some((h, d));
            }
        }
        best.map(|(h, _)| h)
    }
}

/// Range of the Levels gamma (slider and midtone handle).
pub const LEVELS_GAMMA_MIN: f32 = 0.1;
pub const LEVELS_GAMMA_MAX: f32 = 4.0;

/// One handle of Painter's Levels widget: three on the input histogram, two on the output ramp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelsHandle {
    InLow,
    Midtone,
    InHigh,
    OutLow,
    OutHigh,
}

impl LevelsHandle {
    pub const INPUT: [LevelsHandle; 3] = [LevelsHandle::InLow, LevelsHandle::Midtone, LevelsHandle::InHigh];
    pub const OUTPUT: [LevelsHandle; 2] = [LevelsHandle::OutLow, LevelsHandle::OutHigh];
}

impl Default for Levels {
    fn default() -> Self {
        Self { in_low: 0.0, in_high: 1.0, gamma: 1.0, out_low: 0.0, out_high: 1.0, rgb: None, clamp: true }
    }
}

impl Levels {
    /// The RGB (grayscale) handles.
    pub fn range(&self) -> LevelsRange {
        LevelsRange { in_low: self.in_low, in_high: self.in_high, gamma: self.gamma, out_low: self.out_low, out_high: self.out_high }
    }

    pub fn set_range(&mut self, r: LevelsRange) {
        (self.in_low, self.in_high, self.gamma, self.out_low, self.out_high) = (r.in_low, r.in_high, r.gamma, r.out_low, r.out_high);
    }

    /// The handles of one component (`None` = RGB).
    pub fn component(&self, c: Option<usize>) -> LevelsRange {
        match c {
            None => self.range(),
            Some(c) => self.rgb.map_or_else(LevelsRange::default, |r| r[c]),
        }
    }

    /// Change one component's handles; per-component sets that become the identity are dropped.
    pub fn set_component(&mut self, c: Option<usize>, r: LevelsRange) {
        match c {
            None => self.set_range(r),
            Some(c) => {
                let mut all = self.rgb.unwrap_or_default();
                all[c] = r;
                self.rgb = (!all.iter().all(LevelsRange::is_identity)).then_some(all);
            }
        }
    }

    /// Grayscale remap (masks, scalar channels): the RGB handles only.
    pub fn apply(&self, v: f32) -> f32 {
        self.range().apply(v, self.clamp)
    }

    /// Colour remap: the RGB handles, then each component's own.
    pub fn apply_rgb(&self, v: [f32; 3]) -> [f32; 3] {
        let master = self.range();
        std::array::from_fn(|c| {
            let m = master.apply(v[c], self.clamp);
            self.rgb.map_or(m, |r| r[c].apply(m, self.clamp))
        })
    }

    /// Whether only the five RGB values matter (what the GPU path evaluates).
    pub fn is_simple(&self) -> bool {
        self.rgb.is_none() && self.clamp
    }

    /// Painter's Invert button: swap the output handles (of the given component).
    pub fn invert(&mut self, c: Option<usize>) {
        let mut r = self.component(c);
        std::mem::swap(&mut r.out_low, &mut r.out_high);
        self.set_component(c, r);
    }

    /// Painter's Auto button: the input handles at the darkest and brightest input values
    /// (`low`, `high`), the other handles reset.
    pub fn auto(&mut self, c: Option<usize>, low: f32, high: f32) {
        if low.is_finite() && high.is_finite() && high > low {
            self.set_component(c, LevelsRange { in_low: low, in_high: high, ..LevelsRange::default() });
        }
    }

    pub fn valid(&self) -> bool {
        self.range().valid() && self.rgb.is_none_or(|r| r.iter().all(LevelsRange::valid))
    }
}

/// Operand of a Compare Mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOperand {
    /// The channel as composited by the layers below this one.
    #[default]
    LayersBelow,
    /// This layer's own content in the channel.
    ThisLayer,
    /// The mask as evaluated up to the Compare Mask.
    ThisMask,
    /// [`CompareMask::constant`].
    Constant,
}

impl CompareOperand {
    pub const ALL: [Self; 4] = [Self::LayersBelow, Self::ThisLayer, Self::ThisMask, Self::Constant];
    pub fn label(self) -> &'static str {
        match self {
            Self::LayersBelow => "Layers Below",
            Self::ThisLayer => "This Layer",
            Self::ThisMask => "This Mask",
            Self::Constant => "Constant",
        }
    }
}

/// Comparison of a Compare Mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareOp {
    Lesser,
    Within,
    #[default]
    Greater,
}

impl CompareOp {
    pub const ALL: [Self; 3] = [Self::Lesser, Self::Within, Self::Greater];
    pub fn label(self) -> &'static str {
        match self {
            Self::Lesser => "Lesser than",
            Self::Within => "Within tolerance",
            Self::Greater => "Greater than",
        }
    }
}

/// Painter's Compare Mask (mask only): white where `left op right` holds for the chosen
/// channel, with a soft edge below hardness 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompareMask {
    pub channel: subcraft_core::ChannelKind,
    pub left: CompareOperand,
    pub op: CompareOp,
    pub right: CompareOperand,
    pub constant: f32,
    pub tolerance: f32,
    pub hardness: f32,
}

impl Default for CompareMask {
    fn default() -> Self {
        Self::height_combination()
    }
}

impl CompareMask {
    /// Width of the soft edge at hardness 0, in channel value units.
    pub const SOFT_WIDTH: f32 = 0.25;

    /// Painter's "Add mask with height combination": this layer shows where its height rises
    /// above the height of the layers below.
    pub fn height_combination() -> Self {
        Self {
            channel: subcraft_core::ChannelKind::Height,
            left: CompareOperand::ThisLayer,
            op: CompareOp::Greater,
            right: CompareOperand::LayersBelow,
            constant: 0.5,
            tolerance: 0.1,
            hardness: 0.9,
        }
    }

    /// Whether either side reads the composite or the layer (not only the mask and constants).
    pub fn reads_layers(&self) -> bool {
        [self.left, self.right].iter().any(|o| matches!(o, CompareOperand::LayersBelow | CompareOperand::ThisLayer))
    }

    /// The mask value for operand values `l` and `r`: 1 where the comparison holds, 0 where it
    /// does not, linear over `(1 - hardness) * SOFT_WIDTH` around the boundary.
    pub fn eval(&self, l: f32, r: f32) -> f32 {
        let margin = match self.op {
            CompareOp::Lesser => r - l,
            CompareOp::Greater => l - r,
            CompareOp::Within => self.tolerance - (l - r).abs(),
        };
        let w = (1.0 - self.hardness.clamp(0.0, 1.0)) * Self::SOFT_WIDTH;
        if w <= 0.0 {
            // Hard: the strict comparisons exclude equality, Within includes it.
            let holds = if self.op == CompareOp::Within { margin >= 0.0 } else { margin > 0.0 };
            return f32::from(u8::from(holds));
        }
        (margin / w + 0.5).clamp(0.0, 1.0)
    }

    pub fn valid(&self) -> bool {
        [self.constant, self.tolerance, self.hardness].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    }
}

/// Mask generator: derives coverage from baked mesh maps (the basis of smart masks).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Generator {
    pub kind: GeneratorKind,
    /// Threshold / center of the transition.
    pub level: f32,
    /// Transition width.
    pub softness: f32,
    pub invert: bool,
    /// Procedural breakup applied to the threshold (0 = none).
    pub noise_amount: f32,
    pub noise: ProceduralParams,
    /// Seamless object-space volume noise instead of repeating axis projections. Absent in
    /// older projects/recipes: preserve their original pattern exactly.
    #[serde(default)]
    pub organic_breakup: bool,
    /// Geometry-aware wear. Missing in older recipes: retain their exact threshold behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge_spread: Option<EdgeSpread>,
    /// World direction for `Directional` (normalized on use).
    pub direction: [f32; 3],
    /// World axis for `PositionGradient`. Absent in older projects: Y, their original behavior.
    #[serde(default, skip_serializing_if = "GradientAxis::is_y")]
    pub axis: GradientAxis,
    /// Moves the breakup noise through the model (object space, in units of the model's longest
    /// dimension; the editor shows percent), so a pattern can be slid without changing its seed.
    /// Absent in older projects: no offset, their original pattern.
    #[serde(default, skip_serializing_if = "is_zero_offset")]
    pub offset: [f32; 3],
    /// Substance Painter's extra generator controls (edges masking, wear's AO masking, curvature
    /// weight, smoothness). Absent in older projects and in generators made in SubCraft: they keep
    /// their exact behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub painter: Option<PainterControls>,
    /// "Micro effect": also writes this generator's pattern into the Normal / Height channels of the
    /// layers below. Absent (the default, and in every older project): colour channels only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub micro: Option<MicroEffect>,
    /// "Micro details": also read the Normal / Height of the layers below as extra curvature and
    /// occlusion (Painter's Use Micro Details). Absent (the default, and in every older project):
    /// the baked maps only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub micro_details: Option<MicroDetails>,
    /// Input image (ADR-0045): an anchor point read instead of the baked mesh map (Edges, Dirt,
    /// Concave, Ambient Occlusion and Mesh Map kinds). Absent: the mesh map, as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<crate::anchor::AnchorInput>,
    /// Curvature generator (`MeshMap(Curvature)`) mode and detail sizes. Absent (the default, and
    /// in every older project): the baked map itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curvature: Option<CurvatureDetail>,
    /// Settings of [`GeneratorKind::MaskEditor`]. Absent for every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editor: Option<MaskEditor>,
    /// Settings of the position, UV and conversion generators (3D Distance, 3D Linear Gradient,
    /// UV Random Color, Grayscale Conversion) and the Light's attenuation. Absent: their defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<ShapeSettings>,
    /// Settings of [`GeneratorKind::FiberGlass`]. Absent for every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fiber: Option<FiberSettings>,
    /// Settings of [`GeneratorKind::MaskBuilder`]. Absent for every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder: Option<MaskBuilder>,
    /// Settings of [`GeneratorKind::DrippingRust`]. Absent for every other kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drip: Option<DripSettings>,
    /// Color channels (R, G, B) of a color mesh map that a `MeshMap` generator reads; the mask is
    /// the brightest checked one, 0 with none checked. Absent (the default, and in every older
    /// project): red only. Grayscale maps ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_channels: Option<[bool; 3]>,
}

/// The rust and its drips of [`GeneratorKind::DrippingRust`]. The generator's Level is Painter's
/// Rust Spreading, its Softness the Spreading Smoothness, its axis the Position axis (up).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DripSettings {
    /// Rust Contrast: how hard the rust's border is (0 = as soft as the Spreading Smoothness
    /// makes it, 1 = a hard border).
    pub contrast: f32,
    /// Drips Intensity: how strongly the streaks show under the rust (0 = no drips).
    pub intensity: f32,
    /// Drips Smoothness: how much neighbouring streaks merge on their way down (0 = thin,
    /// separate streaks, 1 = one soft stain).
    pub smoothness: f32,
    /// How far the drips run down the surface, as a share of the model's size along the axis
    /// (Painter's Drips Samples Amount: more samples reach further).
    pub length: f32,
}

impl Default for DripSettings {
    fn default() -> Self { Self { contrast: 0.5, intensity: 0.7, smoothness: 0.3, length: 0.25 } }
}

impl DripSettings {
    pub fn valid(&self) -> bool {
        [self.contrast, self.intensity, self.smoothness, self.length].iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    }
}

/// The woven glass mat of [`GeneratorKind::FiberGlass`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FiberSettings {
    /// How strongly the weave frays the wear (0 = plain edge wear, 1 = only strands survive
    /// where the wear thins out).
    pub amount: f32,
    /// Strands across the model's longest side (or across the UV square without tri-planar).
    pub scale: f32,
    /// Random loose strands and uneven strand width (0 = a perfect weave).
    pub irregularity: f32,
    /// Painter's Use Triplanar: the weave follows the model, without seams. Off: UV space.
    pub triplanar: bool,
}

impl Default for FiberSettings {
    fn default() -> Self { Self { amount: 0.8, scale: 160.0, irregularity: 0.5, triplanar: true } }
}

impl FiberSettings {
    pub const SCALE_RANGE: std::ops::RangeInclusive<f32> = 8.0..=1024.0;

    pub fn valid(&self) -> bool {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        unit(self.amount) && unit(self.irregularity) && self.scale.is_finite() && Self::SCALE_RANGE.contains(&self.scale)
    }

    /// The wear value from the plain edge wear `wear` and the weave `strand` (1 on a strand,
    /// 0 in the gaps): full wear stays full, no wear stays none, and in between the gaps of
    /// the weave drop out first, so the boundary frays into fibres.
    pub fn fray(&self, wear: f32, strand: f32) -> f32 {
        let wear = wear.clamp(0.0, 1.0);
        let amount = self.amount.clamp(0.0, 1.0);
        // The gaps need this much more wear than the strands to show.
        let need = (1.0 - strand.clamp(0.0, 1.0)) * amount * 0.85;
        ((wear - need) / (1.0 - need).max(1e-4)).clamp(0.0, 1.0)
    }

    /// How far a point of the weave reaches past the solid wear, as a share of the fringe (0 =
    /// not at all, close to 1 = to its end): the gaps stay put, the tops of the strands run out
    /// the furthest, so the wear ends in loose fibres.
    pub fn fringe_reach(&self, strand: f32) -> f32 {
        let strand = strand.clamp(0.0, 1.0);
        self.amount.clamp(0.0, 1.0) * strand * strand.sqrt() * 0.95
    }

    /// The fringe is this many times as wide as the solid wear's own reach.
    pub const FRINGE: f32 = 2.2;
}

/// Settings of [`GeneratorKind::MaskBuilder`]. The seven sliders are how much of each
/// contribution is added to the mask; the groups shape each contribution. The global Level /
/// Contrast / Invert and the Seed are the generator's own.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskBuilder {
    pub grunge: f32,
    pub ao: f32,
    pub curvature: f32,
    pub gradient: f32,
    pub world_normal: f32,
    pub scratches: f32,
    pub scatter: f32,
    /// Grunge: pattern repeats relative to the default size.
    pub grunge_scale: f32,
    pub grunge_invert: bool,
    /// Ambient Occlusion: how much of the occlusion is selected, how hard, how noisy.
    pub ao_range: f32,
    pub ao_contrast: f32,
    pub ao_noisiness: f32,
    pub ao_invert: bool,
    pub convex_range: f32,
    pub convex_contrast: f32,
    pub convex_invert: bool,
    pub concave_range: f32,
    pub concave_contrast: f32,
    pub concave_invert: bool,
    /// Curvature: gain on the baked curvature before the ranges (0 = as baked).
    pub curvature_boost: f32,
    pub curvature_noisiness: f32,
    /// Top/Down gradient: how far down from the top it reaches.
    pub gradient_range: f32,
    pub gradient_contrast: f32,
    pub gradient_invert: bool,
    /// World space normal: Top (+Y), Bottom, Front (+X), Back, Right (+Z), Left.
    pub normal: [f32; 6],
    pub scratches_amount: f32,
    pub scratches_scale: f32,
    pub scatter_scale: f32,
    pub scatter_density: f32,
    pub scatter_size: f32,
    pub scatter_size_variation: f32,
    pub scatter_opacity_variation: f32,
}

impl Default for MaskBuilder {
    fn default() -> Self {
        Self {
            grunge: 0.0, ao: 0.5, curvature: 0.5, gradient: 0.0, world_normal: 0.0, scratches: 0.0, scatter: 0.0,
            grunge_scale: 1.0, grunge_invert: false,
            ao_range: 1.0, ao_contrast: 0.0, ao_noisiness: 0.0, ao_invert: false,
            convex_range: 1.0, convex_contrast: 0.0, convex_invert: false,
            concave_range: 0.0, concave_contrast: 0.0, concave_invert: false,
            curvature_boost: 0.0, curvature_noisiness: 0.0,
            gradient_range: 1.0, gradient_contrast: 0.0, gradient_invert: false,
            normal: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            scratches_amount: 0.5, scratches_scale: 1.0,
            scatter_scale: 1.0, scatter_density: 0.5, scatter_size: 0.5, scatter_size_variation: 0.5, scatter_opacity_variation: 0.0,
        }
    }
}

impl MaskBuilder {
    pub const SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.1..=16.0;

    pub fn valid(&self) -> bool {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let scale = |v: f32| v.is_finite() && Self::SCALE_RANGE.contains(&v);
        [self.grunge, self.ao, self.curvature, self.gradient, self.world_normal, self.scratches, self.scatter, self.ao_range, self.ao_contrast, self.ao_noisiness,
            self.convex_range, self.convex_contrast, self.concave_range, self.concave_contrast, self.curvature_boost, self.curvature_noisiness,
            self.gradient_range, self.gradient_contrast, self.scratches_amount, self.scatter_density, self.scatter_size, self.scatter_size_variation, self.scatter_opacity_variation]
            .into_iter().chain(self.normal).all(unit)
            && scale(self.grunge_scale) && scale(self.scratches_scale) && scale(self.scatter_scale)
    }

    /// Range / Contrast of one contribution: the top `range` share of `v` is selected (1 = all of
    /// it, unchanged; 0 = nothing), `contrast` 1 turning the ramp into a hard edge.
    pub fn ranged(v: f32, range: f32, contrast: f32, invert: bool) -> f32 {
        let range = range.clamp(0.0, 1.0);
        let width = ((1.0 - contrast.clamp(0.0, 1.0)) * range).max(1e-4);
        let out = if range <= 0.0 { 0.0 } else { ((v - (1.0 - range)) / width).clamp(0.0, 1.0) };
        if invert { 1.0 - out } else { out }
    }

    /// The world-normal contribution for a unit normal: each side's intensity where it faces.
    pub fn facing(&self, n: [f32; 3]) -> f32 {
        let sides = [n[1], -n[1], n[0], -n[0], n[2], -n[2]];
        sides.iter().zip(self.normal).map(|(s, k)| s.max(0.0) * k).sum::<f32>().clamp(0.0, 1.0)
    }

    /// The mask from the summed contributions: the global Level (as a balance) and Contrast.
    pub fn finish(sum: f32, level: f32, softness: f32) -> f32 {
        balance_contrast(sum.clamp(0.0, 1.0), level.clamp(0.0, 1.0), (1.0 - softness).clamp(0.0, 1.0))
    }
}

/// Parameters of the position, UV and conversion generators. Positions are in the model's
/// bounding box, 0..=1 on each axis (Painter's Position map colours).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShapeSettings {
    /// 3D Distance: the source point.
    pub point: [f32; 3],
    /// 3D Distance: falloff length, in units of the model's longest side.
    pub radius: f32,
    /// 3D Distance: distance kept fully white before the falloff starts (same units).
    pub offset: f32,
    /// 3D Linear Gradient: where the gradient is 0 and where it is 1.
    pub start: [f32; 3],
    pub end: [f32; 3],
    /// Balance / Contrast of the result (see [`balance_contrast`]).
    pub balance: f32,
    pub contrast: f32,
    /// UV Random Color: the random sequence.
    pub seed: u32,
    /// Grayscale Conversion: the source image, how it becomes gray, its tiling and rotation
    /// (degrees; Safe Rotation snaps to 45 degree steps).
    pub texture: Option<subcraft_core::ResourceId>,
    pub grayscale: GrayscaleType,
    pub tile: f32,
    pub rotation: f32,
    pub safe_rotation: bool,
    /// Light: 0 lights the whole model alike; 1 fades it out completely toward the far side.
    pub attenuation: f32,
    /// UV Border Distance: how far from an island border the falloff reaches, in texture
    /// pixels (at most one tile, 64), and how much its ramp is eased (0 = linear).
    pub distance: f32,
    pub smoothness: f32,
    /// UV Checker: cells across the texture, the colour (or one random colour per island), the
    /// opacity of the cell grid lines, and the island border colour and width in pixels.
    pub checker_tile: f32,
    pub checker_random: bool,
    pub checker_color: [f32; 3],
    pub grid_opacity: f32,
    pub border_color: [f32; 3],
    pub border_width: f32,
    /// UV Texel Density: the colours of low, medium and high density.
    pub density_low: [f32; 3],
    pub density_medium: [f32; 3],
    pub density_high: [f32; 3],
}

impl Default for ShapeSettings {
    fn default() -> Self {
        Self {
            point: [0.5; 3],
            radius: 0.5,
            offset: 0.0,
            start: [0.5, 0.0, 0.5],
            end: [0.5, 1.0, 0.5],
            balance: 0.5,
            contrast: 0.0,
            seed: 1,
            texture: None,
            grayscale: GrayscaleType::Luma,
            tile: 1.0,
            rotation: 0.0,
            safe_rotation: false,
            attenuation: 0.0,
            distance: 16.0,
            smoothness: 0.0,
            checker_tile: 8.0,
            checker_random: false,
            checker_color: [0.5; 3],
            grid_opacity: 0.5,
            border_color: [1.0, 0.0, 0.0],
            border_width: 2.0,
            density_low: [0.0, 0.0, 1.0],
            density_medium: [0.0, 1.0, 0.0],
            density_high: [1.0, 0.0, 0.0],
        }
    }
}

impl ShapeSettings {
    pub fn valid(&self) -> bool {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        self.point.iter().chain(&self.start).chain(&self.end).all(|v| v.is_finite() && (-1.0..=2.0).contains(v))
            && self.radius.is_finite() && (0.0..=4.0).contains(&self.radius)
            && self.offset.is_finite() && (0.0..=4.0).contains(&self.offset)
            && unit(self.balance) && unit(self.contrast) && unit(self.attenuation)
            && self.tile.is_finite() && (0.01..=256.0).contains(&self.tile)
            && self.rotation.is_finite() && (-360.0..=360.0).contains(&self.rotation)
            && self.distance.is_finite() && (0.0..=Self::MAX_BORDER_DISTANCE).contains(&self.distance)
            && unit(self.smoothness) && unit(self.grid_opacity)
            && self.checker_tile.is_finite() && (1.0..=256.0).contains(&self.checker_tile)
            && self.border_width.is_finite() && (0.0..=Self::MAX_BORDER_DISTANCE).contains(&self.border_width)
            && [self.checker_color, self.border_color, self.density_low, self.density_medium, self.density_high].iter().flatten().all(|c| c.is_finite() && *c >= 0.0)
    }

    /// Longest distance the UV Border Distance reaches (one tile of texels).
    pub const MAX_BORDER_DISTANCE: f32 = 64.0;

    /// UV Border Distance before Balance / Contrast: 0 at an island border, 1 from `distance`
    /// pixels inside it on, eased toward a smoothstep by `smoothness`.
    pub fn border_value(&self, pixels: f32) -> f32 {
        let d = self.distance.clamp(0.0, Self::MAX_BORDER_DISTANCE);
        let t = if d <= 1e-6 { 1.0 } else { (pixels / d).clamp(0.0, 1.0) };
        t + (t * t * (3.0 - 2.0 * t) - t) * self.smoothness.clamp(0.0, 1.0)
    }

    /// UV Checker colour at `uv`: `base` in the light cells and half of it in the dark ones, the
    /// cell grid drawn over it at `grid_opacity` (white lines 4% of a cell wide), and
    /// `border_color` within `border_width` pixels of an island border (`border_pixels` away).
    pub fn checker_color_at(&self, uv: [f32; 2], base: [f32; 3], border_pixels: f32) -> [f32; 3] {
        if border_pixels < self.border_width {
            return self.border_color;
        }
        let n = self.checker_tile.max(1.0);
        let (x, y) = (uv[0] * n, uv[1] * n);
        let dark = ((x.floor() + y.floor()) as i64).rem_euclid(2) == 1;
        let mut c = if dark { base.map(|v| v * 0.5) } else { base };
        let edge = |v: f32| { let f = v - v.floor(); f.min(1.0 - f) };
        if edge(x).min(edge(y)) < 0.02 {
            let o = self.grid_opacity.clamp(0.0, 1.0);
            c = c.map(|v| v + (1.0 - v) * o);
        }
        c
    }

    /// A saturated colour per UV island (UV Random Color in colour, UV Checker's Random mode):
    /// the island's random value as a hue.
    pub fn island_color(&self, island: u32) -> [f32; 3] {
        let h = self.island_value(island) * 6.0;
        let x = 1.0 - (h.rem_euclid(2.0) - 1.0).abs();
        let rgb = match h as u32 { 0 => [1.0, x, 0.0], 1 => [x, 1.0, 0.0], 2 => [0.0, 1.0, x], 3 => [0.0, x, 1.0], 4 => [x, 0.0, 1.0], _ => [1.0, 0.0, x] };
        // Saturation 0.65, value 0.9.
        rgb.map(|v| 0.9 * (1.0 - 0.65 * (1.0 - v)))
    }

    /// UV Texel Density position 0..=1 of a relative density (1 = the model's longest side
    /// spans the texture once): two octaves below is 0, equal 0.5, two octaves above 1.
    pub fn density_position(relative: f32) -> f32 {
        if relative <= 0.0 || !relative.is_finite() { return 0.0; }
        (relative.log2() / 4.0 + 0.5).clamp(0.0, 1.0)
    }

    /// UV Texel Density colour at a position 0..=1: low to medium to high.
    pub fn density_color(&self, t: f32) -> [f32; 3] {
        let t = t.clamp(0.0, 1.0);
        let (a, b, f) = if t < 0.5 { (self.density_low, self.density_medium, t * 2.0) } else { (self.density_medium, self.density_high, t * 2.0 - 1.0) };
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f)
    }

    /// The rotation in effect: snapped to 45 degree steps with Safe Rotation.
    pub fn effective_rotation(&self) -> f32 {
        if self.safe_rotation { (self.rotation / 45.0).round() * 45.0 } else { self.rotation }
    }

    /// 3D Distance before Balance / Contrast: 1 within `offset` of the point, falling linearly
    /// to 0 over `radius` (`d` in units of the model's longest side).
    pub fn distance_value(&self, d: f32) -> f32 {
        if self.radius <= 1e-6 {
            return if d <= self.offset { 1.0 } else { 0.0 };
        }
        (1.0 - (d - self.offset) / self.radius).clamp(0.0, 1.0)
    }

    /// 3D Linear Gradient before Balance / Contrast: the position projected on start -> end.
    pub fn gradient_value(&self, p: [f32; 3], start: [f32; 3], end: [f32; 3]) -> f32 {
        let d: [f32; 3] = std::array::from_fn(|a| end[a] - start[a]);
        let len2 = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
        if len2 <= 1e-12 {
            return 0.0;
        }
        (((p[0] - start[0]) * d[0] + (p[1] - start[1]) * d[1] + (p[2] - start[2]) * d[2]) / len2).clamp(0.0, 1.0)
    }

    /// UV Random Color: one gray value per UV island, from the island and the seed.
    pub fn island_value(&self, island: u32) -> f32 {
        let mut h = (island as u64) ^ ((self.seed as u64) << 32) ^ 0x9e37_79b9_7f4a_7c15;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^= h >> 33;
        (h >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Light direction from Painter's angles (degrees): horizontal around the up axis (0 = toward
/// +Z, 90 = toward +X), vertical above the horizon (90 = straight up).
pub fn light_direction(horizontal: f32, vertical: f32) -> [f32; 3] {
    let (h, v) = (horizontal.to_radians(), vertical.to_radians());
    [v.cos() * h.sin(), v.sin(), v.cos() * h.cos()]
}

/// Painter's angles (degrees) of a light direction: the inverse of [`light_direction`].
pub fn light_angles(dir: [f32; 3]) -> (f32, f32) {
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt().max(1e-12);
    let (x, y, z) = (dir[0] / len, dir[1] / len, dir[2] / len);
    let vertical = y.clamp(-1.0, 1.0).asin().to_degrees();
    let horizontal = if x.abs() < 1e-6 && z.abs() < 1e-6 { 0.0 } else { x.atan2(z).to_degrees() };
    (horizontal, vertical)
}

/// Which side of the curvature the Curvature generator keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurvatureDetailMode {
    /// The map as baked: convex bright, concave dark, flat at 0.5.
    #[default]
    Both,
    /// Convex edges only: flat and concave black, the sharpest edges white.
    Edges,
    /// Concave cavities only: flat and convex black, the deepest creases white.
    Cavities,
}

impl CurvatureDetailMode {
    pub const ALL: [Self; 3] = [Self::Both, Self::Edges, Self::Cavities];
    pub fn label(self) -> &'static str {
        match self { Self::Both => "Edges and cavities", Self::Edges => "Edges only", Self::Cavities => "Cavities only" }
    }
}

/// Curvature generator options: a mode and the weights of three detail sizes. Fine is the baked
/// map; medium and coarse are the map averaged over about 1/256 and 1/64 of the texture, so broad
/// bevels and large forms show even where the fine bake is thin. `Default` (Both, fine 1, medium
/// and coarse 0) is exactly the baked map.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurvatureDetail {
    pub mode: CurvatureDetailMode,
    pub fine: f32,
    pub medium: f32,
    pub coarse: f32,
}

impl Default for CurvatureDetail {
    fn default() -> Self { Self { mode: CurvatureDetailMode::Both, fine: 1.0, medium: 0.0, coarse: 0.0 } }
}

impl CurvatureDetail {
    /// Largest weight a detail size takes.
    pub const MAX_WEIGHT: f32 = 2.0;

    /// Whether these settings leave the baked map exactly as it is.
    pub fn is_identity(&self) -> bool { *self == Self::default() }
}

/// How a color texture becomes one gray value (the Grayscale Conversion options).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrayscaleType {
    /// Mean of the largest and smallest component (HSL lightness).
    Desaturation,
    /// Rec. 709 luminance.
    #[default]
    Luma,
    Average,
    Max,
    Min,
    Red,
    Green,
    Blue,
}

impl GrayscaleType {
    pub const ALL: [Self; 8] = [Self::Desaturation, Self::Luma, Self::Average, Self::Max, Self::Min, Self::Red, Self::Green, Self::Blue];
    pub fn label(self) -> &'static str {
        match self {
            Self::Desaturation => "Desaturation", Self::Luma => "Luma", Self::Average => "Average", Self::Max => "Max", Self::Min => "Min",
            Self::Red => "Red channel", Self::Green => "Green channel", Self::Blue => "Blue channel",
        }
    }
    pub fn convert(self, c: [f32; 3]) -> f32 {
        let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        match self {
            Self::Desaturation => (max + min) * 0.5,
            Self::Luma => 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2],
            Self::Average => (c[0] + c[1] + c[2]) / 3.0,
            Self::Max => max,
            Self::Min => min,
            Self::Red => c[0],
            Self::Green => c[1],
            Self::Blue => c[2],
        }
    }
}

/// What the Mask Editor's Curvature group extracts from the baked curvature (0.5 = flat).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurvatureMode {
    /// Convex edges: `(c - 0.5) * 2`, clamped.
    #[default]
    Edges,
    /// Concave creases: `(0.5 - c) * 2`, clamped.
    Cavities,
    /// Both: `|c - 0.5| * 2`.
    Dual,
    /// The map as baked.
    Unprocessed,
}

impl CurvatureMode {
    pub const ALL: [Self; 4] = [Self::Edges, Self::Cavities, Self::Dual, Self::Unprocessed];
    pub fn label(self) -> &'static str {
        match self { Self::Edges => "Edges", Self::Cavities => "Cavities", Self::Dual => "Dual", Self::Unprocessed => "Unprocessed" }
    }
    pub fn extract(self, c: f32) -> f32 {
        match self {
            Self::Edges => ((c - 0.5) * 2.0).clamp(0.0, 1.0),
            Self::Cavities => ((0.5 - c) * 2.0).clamp(0.0, 1.0),
            Self::Dual => ((c - 0.5).abs() * 2.0).clamp(0.0, 1.0),
            Self::Unprocessed => c,
        }
    }
}

/// Contrast then brightness, each -1..=1 with 0 neutral: positive contrast stretches around 0.5
/// by `1 / (1 - contrast)` (1 = a hard step), negative compresses by `1 + contrast`; brightness
/// is added. Clamped to 0..=1.
pub fn contrast_brightness(v: f32, contrast: f32, brightness: f32) -> f32 {
    let d = v - 0.5;
    let d = if contrast >= 1.0 { if d > 0.0 { 0.5 } else if d < 0.0 { -0.5 } else { 0.0 } } else if contrast >= 0.0 { d / (1.0 - contrast) } else { d * (1.0 + contrast) };
    (0.5 + d + brightness).clamp(0.0, 1.0)
}

/// Balance / Contrast remap, each 0..=1: a linear ramp `1 - contrast` wide centred on
/// `1 - balance` (Balance 0.5, Contrast 0 is the identity; Contrast 1 a hard threshold; a higher
/// Balance gives more white).
pub fn balance_contrast(v: f32, balance: f32, contrast: f32) -> f32 {
    let (centre, width) = (1.0 - balance, 1.0 - contrast);
    if width <= 1e-6 { return if v >= centre { 1.0 } else { 0.0 }; }
    ((v - (centre - width * 0.5)) / width).clamp(0.0, 1.0)
}

/// A texture contribution of the Mask Editor (its Texture and Texture 2 groups).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorTexture {
    /// The image; none contributes nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource: Option<subcraft_core::ResourceId>,
    pub opacity: f32,
    pub invert: bool,
    pub grayscale: GrayscaleType,
    pub blend: BlendMode,
    /// Repetitions across the UV square (UV) or the model's longest dimension (tri-planar).
    pub scale: f32,
    pub contrast: f32,
    pub brightness: f32,
    pub triplanar: bool,
    /// Sharpness of the blend between the three projection planes, 0..=1.
    pub triplanar_contrast: f32,
    /// Keep the image's aspect ratio: a non-square image repeats `scale` times along its width
    /// and proportionally along its height.
    pub non_square: bool,
}

impl Default for EditorTexture {
    fn default() -> Self {
        Self { resource: None, opacity: 0.0, invert: false, grayscale: GrayscaleType::Luma, blend: BlendMode::Normal, scale: 1.0, contrast: 0.0, brightness: 0.0, triplanar: false, triplanar_contrast: 0.5, non_square: false }
    }
}

impl EditorTexture {
    /// Gray value of a sampled texel through the group's settings.
    pub fn shape(&self, rgb: [f32; 3]) -> f32 {
        let v = contrast_brightness(self.grayscale.convert(rgb).clamp(0.0, 1.0), self.contrast, self.brightness);
        if self.invert { 1.0 - v } else { v }
    }
    /// Texture repetitions along `[U, V]` for an image of `width` x `height`.
    pub fn tiling(&self, width: u32, height: u32) -> [f32; 2] {
        let aspect = if self.non_square && height > 0 { width as f32 / height as f32 } else { 1.0 };
        [self.scale, self.scale * aspect]
    }
    /// Tri-planar blend exponent of `triplanar_contrast` (0 = widest blend, 1 = a hard cut).
    pub fn triplanar_sharpness(&self) -> f32 { 1.0 / (1.0 - self.triplanar_contrast.clamp(0.0, 0.98)) }
}

/// The Mask Editor's Ambient Occlusion group.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorOcclusion {
    pub opacity: f32,
    pub invert: bool,
    pub blend: BlendMode,
    pub balance: f32,
    pub contrast: f32,
}

impl Default for EditorOcclusion {
    fn default() -> Self { Self { opacity: 0.0, invert: false, blend: BlendMode::Normal, balance: 0.5, contrast: 0.0 } }
}

impl EditorOcclusion {
    pub fn shape(&self, ao: f32) -> f32 {
        let v = balance_contrast(ao, self.balance, self.contrast);
        if self.invert { 1.0 - v } else { v }
    }
}

/// The Mask Editor's Curvature group.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorCurvature {
    pub opacity: f32,
    pub invert: bool,
    pub blend: BlendMode,
    pub mode: CurvatureMode,
    pub contrast: f32,
    pub brightness: f32,
}

impl Default for EditorCurvature {
    fn default() -> Self { Self { opacity: 1.0, invert: false, blend: BlendMode::Normal, mode: CurvatureMode::Edges, contrast: 0.0, brightness: 0.0 } }
}

impl EditorCurvature {
    pub fn shape(&self, curvature: f32) -> f32 {
        let v = contrast_brightness(self.mode.extract(curvature), self.contrast, self.brightness);
        if self.invert { 1.0 - v } else { v }
    }
}

/// One direction (Right to Left, Top To Bottom, Front to Back) of a directional group.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorDirection {
    /// How much of this direction's gradient is blended in, 0..=1.
    pub amount: f32,
    pub invert: bool,
    pub blend: BlendMode,
}

impl Default for EditorDirection {
    fn default() -> Self { Self { amount: 0.0, invert: false, blend: BlendMode::Normal } }
}

/// The Mask Editor's World Space Normal and Position Gradient groups: three per-axis gradients
/// blended in order (X = Right to Left, Y = Top To Bottom, Z = Front to Back), then remapped.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorDirections {
    pub opacity: f32,
    pub invert: bool,
    pub blend: BlendMode,
    pub balance: f32,
    pub contrast: f32,
    pub brightness: f32,
    pub axes: [EditorDirection; 3],
}

impl Default for EditorDirections {
    fn default() -> Self {
        // Top To Bottom on, the other two off: the group shows something as soon as its opacity is raised.
        let axis = |amount| EditorDirection { amount, ..EditorDirection::default() };
        Self { opacity: 0.0, invert: false, blend: BlendMode::Normal, balance: 0.5, contrast: 0.0, brightness: 0.0, axes: [axis(0.0), axis(1.0), axis(0.0)] }
    }
}

impl EditorDirections {
    pub const AXIS_LABELS: [&'static str; 3] = ["Right to Left", "Top To Bottom", "Front to Back"];

    /// The group's value from the three per-axis gradients (each 0..=1, 1 = right / top / front).
    /// `blend(mode, below, value)` is the grayscale blend function.
    pub fn shape(&self, gradients: [f32; 3], blend: impl Fn(BlendMode, f32, f32) -> f32) -> f32 {
        let mut v = 0.0;
        for (axis, g) in self.axes.iter().zip(gradients) {
            let amount = axis.amount.clamp(0.0, 1.0);
            if amount > 0.0 {
                let g = if axis.invert { 1.0 - g } else { g }.clamp(0.0, 1.0);
                v += (blend(axis.blend, v, g).clamp(0.0, 1.0) - v) * amount;
            }
        }
        let v = (balance_contrast(v, self.balance, self.contrast) + self.brightness).clamp(0.0, 1.0);
        if self.invert { 1.0 - v } else { v }
    }
}

/// The Mask Editor's Thickness group.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorThickness {
    pub opacity: f32,
    pub invert: bool,
    pub contrast: f32,
    pub brightness: f32,
}

impl Default for EditorThickness {
    fn default() -> Self { Self { opacity: 0.0, invert: false, contrast: 0.0, brightness: 0.0 } }
}

impl EditorThickness {
    pub fn shape(&self, thickness: f32) -> f32 {
        let v = contrast_brightness(thickness, self.contrast, self.brightness);
        if self.invert { 1.0 - v } else { v }
    }
}

/// Settings of [`GeneratorKind::MaskEditor`]: seven contributions (two textures and five mesh-map
/// groups) blended bottom to top over black, each by its own opacity and blending mode, then the
/// global Blur, Balance, Contrast and Invert.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskEditor {
    pub global_invert: bool,
    /// Gaussian radius in texture pixels applied to the blended contributions (0 = none).
    pub global_blur: f32,
    pub global_balance: f32,
    pub global_contrast: f32,
    pub texture: EditorTexture,
    pub texture2: EditorTexture,
    pub occlusion: EditorOcclusion,
    pub curvature: EditorCurvature,
    pub world_normal: EditorDirections,
    pub position: EditorDirections,
    pub thickness: EditorThickness,
}

impl Default for MaskEditor {
    fn default() -> Self {
        Self {
            global_invert: false, global_blur: 0.0, global_balance: 0.5, global_contrast: 0.0,
            texture: EditorTexture::default(), texture2: EditorTexture::default(), occlusion: EditorOcclusion::default(), curvature: EditorCurvature::default(),
            world_normal: EditorDirections::default(), position: EditorDirections::default(), thickness: EditorThickness::default(),
        }
    }
}

impl MaskEditor {
    /// Largest global blur radius, in pixels (the Blur filter's limit).
    pub const MAX_BLUR: f32 = 32.0;

    /// The global blur radius in effect (0 for anything out of range or non-finite).
    pub fn blur_radius(&self) -> f32 {
        if self.global_blur.is_finite() { self.global_blur.clamp(0.0, Self::MAX_BLUR) } else { 0.0 }
    }

    /// The final value from the blended (and blurred) contributions: Balance, Contrast, Invert.
    pub fn finish(&self, v: f32) -> f32 {
        let v = balance_contrast(v.clamp(0.0, 1.0), self.global_balance, self.global_contrast);
        if self.global_invert { 1.0 - v } else { v }
    }

    /// The image resources the two texture groups read.
    pub fn resources(&self) -> impl Iterator<Item = subcraft_core::ResourceId> {
        [self.texture.resource, self.texture2.resource].into_iter().flatten()
    }

    /// Whether every number is finite and inside the range its control offers.
    pub fn valid(&self) -> bool {
        let unit = |v: f32| v.is_finite() && (0.0..=1.0).contains(&v);
        let signed = |v: f32| v.is_finite() && (-1.0..=1.0).contains(&v);
        let texture = |t: &EditorTexture| unit(t.opacity) && t.scale.is_finite() && (0.01..=256.0).contains(&t.scale) && signed(t.contrast) && signed(t.brightness) && unit(t.triplanar_contrast);
        let directions = |d: &EditorDirections| unit(d.opacity) && unit(d.balance) && unit(d.contrast) && signed(d.brightness) && d.axes.iter().all(|a| unit(a.amount));
        self.global_blur.is_finite() && (0.0..=Self::MAX_BLUR).contains(&self.global_blur) && unit(self.global_balance) && unit(self.global_contrast)
            && texture(&self.texture) && texture(&self.texture2)
            && unit(self.occlusion.opacity) && unit(self.occlusion.balance) && unit(self.occlusion.contrast)
            && unit(self.curvature.opacity) && signed(self.curvature.contrast) && signed(self.curvature.brightness)
            && directions(&self.world_normal) && directions(&self.position)
            && unit(self.thickness.opacity) && signed(self.thickness.contrast) && signed(self.thickness.brightness)
    }
}


/// Painter's "Use Micro Details": a generator also reads the Normal and Height of the layers
/// below it, so the fine relief of a material (a normal map's scratches, a height map's grooves)
/// adds curvature and occlusion on top of the baked maps. Wear then catches the small raised
/// details and dirt settles into the small crevices, as in Painter. The reverse of
/// [`MicroEffect`], which writes a generator's mask into Normal / Height.
///
/// `amount` is the one control most people need; the rest are Painter's Micro Details group.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MicroDetails {
    /// Master switch (Painter's Use Micro Details). Stored so unticking keeps the tuned values.
    pub enabled: bool,
    /// How strongly the micro curvature / occlusion are mixed into the baked maps, 0..1.
    pub amount: f32,
    /// Read the Normal channel of the layers below (Painter's Micro Normal).
    pub micro_normal: bool,
    /// Read the Height channel of the layers below (Painter's Micro Height).
    pub micro_height: bool,
    /// How the curvature is measured from the micro normal.
    pub curvature_type: MicroCurvatureType,
    /// Strength of the micro curvature, 0..4 (Painter's Curvature Intensity).
    pub curvature_intensity: f32,
    /// Strength of the height relief in the micro normal, 0..4 (Painter's Height Details Intensity).
    pub height_intensity: f32,
    /// Reach of the micro occlusion, 0..1 (1 = 32 texels at 2048, scaled with the resolution).
    pub ao_radius: f32,
    /// Darkness of the micro occlusion, 0..1 (Painter's AO Depth).
    pub ao_depth: f32,
}

/// How [`MicroDetails`] measures curvature from the micro normal (Painter's Curvature Type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroCurvatureType {
    /// Central differences: the sharpest, one texel.
    #[default]
    Standard,
    /// Sobel kernel: a little smoother, less sensitive to noise.
    Sobel,
    /// Over two texels with a box average across: soft, for noisy or very fine normal maps.
    Smooth,
}

impl MicroCurvatureType {
    pub const ALL: [Self; 3] = [Self::Standard, Self::Sobel, Self::Smooth];
    pub fn label(self) -> &'static str {
        match self { Self::Standard => "Standard", Self::Sobel => "Sobel", Self::Smooth => "Smooth" }
    }
}

impl Default for MicroDetails {
    fn default() -> Self {
        Self { enabled: false, amount: 1.0, micro_normal: true, micro_height: true, curvature_type: MicroCurvatureType::Standard, curvature_intensity: 1.0, height_intensity: 1.0, ao_radius: 0.25, ao_depth: 0.5 }
    }
}

impl MicroDetails {
    /// Largest micro-occlusion radius in texels at 2048 (`ao_radius` = 1).
    pub const MAX_AO_TEXELS: f32 = 32.0;
    /// Texels beyond its own that a micro-details generator may read: the occlusion radius at
    /// 4096 plus the curvature stencil. The evaluated radius never exceeds it, so dirty-tile
    /// expansion stays conservative at any resolution.
    pub fn support(&self) -> u32 {
        (1.0 + self.ao_radius.clamp(0.0, 1.0) * (Self::MAX_AO_TEXELS - 1.0) * 2.0).ceil() as u32 + 2
    }
    /// Whether it changes anything.
    pub fn active(&self) -> bool {
        self.enabled && self.amount.is_finite() && self.amount > 0.0 && (self.micro_normal || self.micro_height)
    }
}

/// Settings of a generator's micro effect (see [`Generator::micro`]). `Default` is the neutral
/// "off" state; [`MicroEffect::enabled_for`] gives the settings a freshly ticked checkbox starts with.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MicroEffect {
    /// Master switch. Stored (rather than removing the struct) so unticking keeps the tuned values.
    pub enabled: bool,
    /// Height change at full mask, 0..1 (1 = [`MicroEffect::MAX_HEIGHT`] height units).
    pub amount: f32,
    /// Raise (dirt fills, deposits) or carve (wear chips) the height.
    pub direction: MicroDirection,
    /// Modulate the height with the generator's own fine grain, so the micro surface is as
    /// speckled as the mask. Off: the height follows the smooth mask only.
    pub grain_follows: bool,
}

/// Which way a micro effect moves the height.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicroDirection { Raise, Carve }

impl MicroDirection {
    pub fn sign(self) -> f32 { match self { Self::Raise => 1.0, Self::Carve => -1.0 } }
    pub fn label(self) -> &'static str { match self { Self::Raise => "Raise", Self::Carve => "Carve" } }
}

impl Default for MicroEffect {
    fn default() -> Self { Self { enabled: false, amount: 0.5, direction: MicroDirection::Raise, grain_follows: true } }
}

impl MicroEffect {
    /// Height units written by `amount` = 1 at full mask.
    pub const MAX_HEIGHT: f32 = 0.1;

    /// The micro settings a generator of `kind` starts with when the checkbox is ticked: edge wear
    /// chips (carves), everything else deposits (raises).
    pub fn enabled_for(kind: GeneratorKind) -> Self {
        Self {
            enabled: true,
            direction: if kind == GeneratorKind::Edges { MicroDirection::Carve } else { MicroDirection::Raise },
            ..Self::default()
        }
    }

    /// Signed height at full mask (0 when off or non-finite).
    pub fn height(&self) -> f32 {
        if !self.enabled || !self.amount.is_finite() { return 0.0; }
        self.direction.sign() * self.amount.clamp(0.0, 1.0) * Self::MAX_HEIGHT
    }
}

/// Controls of Painter's `Dirt` and `Metal Edge Wear` generators that a plain threshold generator
/// lacks. Every field is a strength 0..1 whose neutral value (`Default`) changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PainterControls {
    /// Dirt: fraction of convex edges removed from the dirt (Painter `edges_masking`; 0 = none).
    pub edges_masking: f32,
    /// Wear: fraction of the wear removed where the surface is occluded (Painter
    /// `Ambient_Occlusion_Masking`; 0 = none).
    pub ao_masking: f32,
    /// Wear: strength of the baked curvature detail next to the geometric edge band
    /// (Painter `Curvature_Weight`; 1 = as before).
    pub curvature_weight: f32,
    /// Wear: extra softening of the band edge (Painter `Edges_Smoothness`; 0 = none).
    pub smoothness: f32,
    /// Multiplier of the breakup noise's pattern scale (Painter `Grunge_Scale` relative to the
    /// default; 1 = as before).
    pub grunge_scale: f32,
    /// Painter's grunge also leaves a soft low-level tail where the threshold would give none (its
    /// dirt reads 0.05 to 0.15 over unoccluded surfaces at Grunge Amount 0.61): the breakup noise
    /// times this is added to the mask, which never exceeds 1 (0 = no tail).
    #[serde(default)]
    pub grunge_floor: f32,
    /// Fine grain (a noise six times finer than the breakup) that speckles the threshold, so wear
    /// edges chip and dirt falls off in grains instead of smooth bands (0 = none).
    #[serde(default)]
    pub grain: f32,
    /// Break the mask up with the bundled grayscale grunge map (a photo-like dirt texture, as
    /// Painter's generators do) instead of the smooth organic volume noise. Absent in older
    /// projects: false, their original pattern. Not written when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub grunge_map: bool,
    /// Painter's custom grunge (Use Custom Grunge): an image that replaces the breakup noise,
    /// projected tri-planar on the model at the pattern size. Absent: the noise or grunge map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_grunge: Option<subcraft_core::ResourceId>,
}

impl Default for PainterControls {
    fn default() -> Self { Self { edges_masking: 0.0, ao_masking: 0.0, curvature_weight: 1.0, smoothness: 0.0, grunge_scale: 1.0, grunge_floor: 0.0, grain: 0.0, grunge_map: false, custom_grunge: None } }
}

fn is_zero_offset(offset: &[f32; 3]) -> bool { *offset == [0.0; 3] }

/// World axis a position gradient runs along (0 at the mesh minimum, 1 at its maximum).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GradientAxis { X, #[default] Y, Z }

impl GradientAxis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];
    pub fn is_y(&self) -> bool { *self == Self::Y }
    pub fn index(self) -> usize { match self { Self::X => 0, Self::Y => 1, Self::Z => 2 } }
    pub fn label(self) -> &'static str { match self { Self::X => "X", Self::Y => "Y", Self::Z => "Z" } }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EdgeSpread {
    /// Reach as percent of the mesh's longest dimension, independent of Level.
    pub distance: f32,
    /// Irregularity of the boundary, independent of holes from Breakup.
    pub variation: f32,
    /// Level is the amount of wear: it sets how far into the Spread reach the wear extends
    /// (0 = none, 1 = the whole reach). False keeps the original behavior, where Level only
    /// selected baked convex detail and Spread alone set the reach. Not written when false, so
    /// older projects round-trip unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub level_reach: bool,
}

impl EdgeSpread {
    /// Fraction of the reach that Level 0..1 uncovers: steep at first so low Levels still show
    /// wear beyond the edge itself, smooth and strictly increasing, 0 at Level 0.
    pub fn level_extent(level: f32) -> f32 { level.clamp(0.0, 1.0).powf(0.4) }
}

impl Default for EdgeSpread {
    fn default() -> Self { Self { distance: 2.5, variation: 0.8, level_reach: true } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeneratorKind {
    /// Convex edges from the curvature map.
    Edges,
    /// Cavities from ambient occlusion.
    Cavity,
    /// Upward-facing surfaces (world normal · direction).
    Directional,
    /// Gradient along a world axis (`Generator::axis`, default Y) within the mesh bounds.
    PositionGradient,
    /// Concave creases and crevices from the curvature map (the counterpart of `Edges`).
    Concave,
    /// Raw mesh map value.
    MeshMap(MeshMapKind),
    /// Painter's Ambient Occlusion generator: occluded areas white (1 - baked AO), a smooth
    /// Balance / Contrast remap with no breakup by default.
    AmbientOcclusion,
    /// Painter's Mask Editor: textures and mesh maps blended by per-group opacity and blending
    /// mode, with global Blur / Balance / Contrast ([`Generator::editor`]).
    MaskEditor,
    /// Painter's 3D Distance: white at a point of the model, fading with the distance from it.
    #[serde(rename = "distance_3d")]
    Distance3D,
    /// Painter's 3D Linear Gradient: 0 at one point of the model, 1 at another.
    #[serde(rename = "linear_gradient_3d")]
    LinearGradient3D,
    /// Painter's UV Random Color (as a mask): one random gray per UV island.
    UvRandomColor,
    /// Painter's Grayscale Conversion: an image turned gray.
    GrayscaleConversion,
    /// Painter's UV Border Distance: a falloff from the borders of the UV islands.
    UvBorderDistance,
    /// Painter's UV Checker: a checker in UV space with island borders marked (colour on a
    /// layer's content, its brightness in a mask).
    UvChecker,
    /// Painter's UV Texel Density: a colour from low to high texel density.
    UvTexelDensity,
    /// Painter's Fiber Glass Edge Wear: the edge wear of `Edges`, frayed into a woven mat of
    /// glass fibres where the coat thins out ([`Generator::fiber`]).
    FiberGlass,
    /// Painter's Mask Builder (the legacy Mask Editor): grunge, occlusion, curvature, a top/down
    /// gradient, the world normal, scratches and scattered dots added together, then one global
    /// Level / Contrast ([`Generator::builder`]).
    MaskBuilder,
    /// Painter's Dripping Rust: rust on the edges and in the cavities, with streaks running
    /// down the surface under it ([`Generator::drip`]).
    DrippingRust,
}

impl GeneratorKind {
    pub fn label(self) -> String {
        match self {
            GeneratorKind::Edges => "Edges".into(),
            GeneratorKind::Cavity => "Dirt".into(),
            GeneratorKind::Directional => "Directional".into(),
            GeneratorKind::PositionGradient => "Position Gradient".into(),
            GeneratorKind::Concave => "Concave Curvature".into(),
            GeneratorKind::MeshMap(m) => format!("Mesh Map: {}", m.display_name()),
            GeneratorKind::AmbientOcclusion => "Ambient Occlusion".into(),
            GeneratorKind::MaskEditor => "Mask Editor".into(),
            GeneratorKind::Distance3D => "3D Distance".into(),
            GeneratorKind::LinearGradient3D => "3D Linear Gradient".into(),
            GeneratorKind::UvRandomColor => "UV Random Color".into(),
            GeneratorKind::GrayscaleConversion => "Grayscale Conversion".into(),
            GeneratorKind::UvBorderDistance => "UV Border Distance".into(),
            GeneratorKind::UvChecker => "UV Checker".into(),
            GeneratorKind::UvTexelDensity => "UV Texel Density".into(),
            GeneratorKind::FiberGlass => "Fiber Glass Edge Wear".into(),
            GeneratorKind::MaskBuilder => "Mask Builder".into(),
            GeneratorKind::DrippingRust => "Dripping Rust".into(),
        }
    }

    /// Edge wear kinds: they share the wear model, its controls and its defaults.
    pub fn is_edge_wear(self) -> bool {
        matches!(self, GeneratorKind::Edges | GeneratorKind::FiberGlass)
    }

    /// Kinds that produce a colour when used on a layer's content (gray in a mask).
    pub fn has_color(self) -> bool {
        matches!(self, GeneratorKind::UvRandomColor | GeneratorKind::UvChecker | GeneratorKind::UvTexelDensity)
    }

    /// Kinds whose settings live in [`Generator::shape`] (Light keeps Level / Softness and only
    /// reads its attenuation there).
    pub fn uses_shape(self) -> bool {
        matches!(self, GeneratorKind::Distance3D | GeneratorKind::LinearGradient3D | GeneratorKind::UvRandomColor | GeneratorKind::GrayscaleConversion | GeneratorKind::UvBorderDistance | GeneratorKind::UvChecker | GeneratorKind::UvTexelDensity)
    }

    /// Painter-style kinds whose Level / Softness the editor shows as Painter's own controls
    /// (Dirt Level / Dirt Contrast, Wear Level / Wear Contrast, Balance / Contrast).
    pub fn uses_painter_names(self) -> bool {
        matches!(self, GeneratorKind::Edges | GeneratorKind::FiberGlass | GeneratorKind::Cavity | GeneratorKind::AmbientOcclusion | GeneratorKind::MeshMap(_))
    }
}

impl Generator {
    /// A generator as "add generator" creates it, with Substance Painter's defaults for the kinds
    /// Painter has: Dirt (Dirt Level 0.75, Dirt Contrast 0.39, Grunge Amount 0.52, Pattern size 16%,
    /// Edges Masking 0, Grunge Floor 0.73, grunge from the bundled grunge map, Grain 0), Metal Edge
    /// Wear (owner defaults: Wear Level 0.5, Wear Contrast 0, Grunge Amount 0.5, Pattern size 3%, grunge map), Ambient
    /// Occlusion (Balance 0.53, Contrast 0, no breakup, Pattern size 12.5%) and raw mesh maps
    /// (Balance 0.5, Contrast 0: the map itself, smooth, no breakup). Seed 1, offsets 0.
    pub fn new(kind: GeneratorKind) -> Self {
        let mut noise = ProceduralParams::new(crate::fill::ProceduralKind::Clouds);
        // Pattern size 12.5%; Dirt 16%.
        // Edge wear: Pattern size 3% (owner's defaults, 2026-11-22).
        noise.scale = match kind { GeneratorKind::Cavity => 100.0 / 16.0, GeneratorKind::Edges | GeneratorKind::FiberGlass => 100.0 / 3.0, _ => 8.0 };
        let (level, softness, noise_amount) = match kind {
            // Dirt Level 0.75 = threshold 0.25 on the occlusion; Dirt Contrast 0.39; Grunge Amount 0.52.
            GeneratorKind::Cavity => (0.25, 0.61, 0.52),
            // Owner's defaults (2026-11-22): Wear Level 0.5, Wear Contrast 0, Grunge Amount 0.5.
            GeneratorKind::Edges | GeneratorKind::FiberGlass => (0.5, 1.0, 0.5),
            // Level 0.5, Contrast 0: the summed contributions as they are.
            GeneratorKind::MaskBuilder => (0.5, 1.0, 0.0),
            // Rust Spreading 0.5, Spreading Smoothness 0.3, broken up by the organic noise.
            GeneratorKind::DrippingRust => (0.5, 0.3, 0.6),
            GeneratorKind::Concave => (0.5, 0.15, 0.3),
            // Balance 0.53 (threshold 0.47), Contrast 0: smoothstep over the whole range, smooth.
            GeneratorKind::AmbientOcclusion => (0.47, 1.0, 0.0),
            // Balance 0.5, Contrast 0: the map itself.
            GeneratorKind::MeshMap(_) => (0.5, 1.0, 0.0),
            GeneratorKind::Directional | GeneratorKind::PositionGradient => (0.5, 0.15, 0.0),
            // Unused by the Mask Editor (its own settings are in `editor`) and the shape kinds
            // (theirs are in `shape`).
            GeneratorKind::MaskEditor | GeneratorKind::Distance3D | GeneratorKind::LinearGradient3D | GeneratorKind::UvRandomColor | GeneratorKind::GrayscaleConversion | GeneratorKind::UvBorderDistance | GeneratorKind::UvChecker | GeneratorKind::UvTexelDensity => (0.5, 1.0, 0.0),
        };
        Self {
            kind,
            level,
            softness,
            invert: false,
            noise_amount,
            noise,
            organic_breakup: matches!(kind, GeneratorKind::Edges | GeneratorKind::FiberGlass | GeneratorKind::Cavity | GeneratorKind::Concave | GeneratorKind::DrippingRust),
            edge_spread: kind.is_edge_wear().then(EdgeSpread::default),
            direction: [0.0, 1.0, 0.0],
            axis: GradientAxis::Y,
            offset: [0.0; 3],
            // Dirt and Edge wear break up with the grunge map; its own detail replaces the fine grain.
            painter: matches!(kind, GeneratorKind::Edges | GeneratorKind::FiberGlass | GeneratorKind::Cavity).then(|| PainterControls {
                edges_masking: 0.0,
                grunge_floor: if kind == GeneratorKind::Cavity { 0.73 } else { 0.0 },
                grunge_map: true,
                ..PainterControls::default()
            }),
            micro: None,
            micro_details: None,
            input: None,
            curvature: None,
            editor: (kind == GeneratorKind::MaskEditor).then(MaskEditor::default),
            shape: kind.uses_shape().then(ShapeSettings::default),
            fiber: (kind == GeneratorKind::FiberGlass).then(FiberSettings::default),
            builder: (kind == GeneratorKind::MaskBuilder).then(MaskBuilder::default),
            drip: (kind == GeneratorKind::DrippingRust).then(DripSettings::default),
            map_channels: None,
        }
    }

    /// The channels of the mesh map this generator reads (see [`Generator::map_channels`]):
    /// red only for grayscale maps and when none are set.
    pub fn mesh_map_channels(&self) -> [bool; 3] {
        match (self.kind, self.map_channels) {
            (GeneratorKind::MeshMap(k), Some(c)) if k.components() == 3 => c,
            _ => [true, false, false],
        }
    }

    /// The value a `MeshMap` generator reads from one texel of its map: the brightest of the
    /// channels in [`Generator::mesh_map_channels`].
    pub fn mesh_map_value(&self, texel: [f32; 3]) -> f32 {
        let c = self.mesh_map_channels();
        (0..3).filter(|&i| c[i]).map(|i| texel[i]).fold(None, |m: Option<f32>, v| Some(m.map_or(v, |m| m.max(v)))).unwrap_or(0.0)
    }

    /// The Dripping Rust settings in effect (the defaults when absent).
    pub fn drip_settings(&self) -> DripSettings { self.drip.unwrap_or_default() }

    /// The fibre settings in effect (the defaults when absent).
    pub fn fiber_settings(&self) -> FiberSettings { self.fiber.unwrap_or_default() }

    /// The Mask Builder settings in effect (the defaults when absent).
    pub fn builder_settings(&self) -> MaskBuilder { self.builder.unwrap_or_default() }

    /// The plain edge wear a Fiber Glass Edge Wear frays: the same generator as `Edges`, not
    /// inverted (the fibres go on first, the Invert last).
    pub fn fiber_base(&self) -> Generator {
        Generator { kind: GeneratorKind::Edges, invert: false, fiber: None, ..*self }
    }

    /// The position / UV / conversion settings in effect (defaults when absent).
    pub fn shape_settings(&self) -> ShapeSettings {
        self.shape.unwrap_or_default()
    }

    /// The Mask Editor settings in effect (the defaults when the kind is set but they are absent).
    pub fn editor_settings(&self) -> MaskEditor { self.editor.unwrap_or_default() }

    /// Global blur radius (pixels) of a Mask Editor; 0 for every other kind.
    pub fn editor_blur(&self) -> f32 {
        if self.kind == GeneratorKind::MaskEditor { self.editor_settings().blur_radius() } else { 0.0 }
    }

    /// Switch the generator to `kind`, creating the Mask Editor settings when it needs them. A
    /// different kind starts from its own look (level, contrast, breakup, organic breakup, edge
    /// spread and grunge controls of [`Generator::new`]), as picking another generator does in
    /// Painter: an Edge wear switched to Ambient Occlusion used to keep its breakup, so the AO came
    /// out broken up instead of smooth. The seed, invert, input, micro effect and the Mask Editor /
    /// shape settings are kept.
    pub fn set_kind(&mut self, kind: GeneratorKind) {
        if kind != self.kind {
            let fresh = Generator::new(kind);
            self.level = fresh.level;
            self.softness = fresh.softness;
            self.noise_amount = fresh.noise_amount;
            self.noise.scale = fresh.noise.scale;
            self.organic_breakup = fresh.organic_breakup;
            self.edge_spread = fresh.edge_spread;
            self.painter = fresh.painter;
        }
        self.kind = kind;
        if kind == GeneratorKind::MaskEditor && self.editor.is_none() { self.editor = Some(MaskEditor::default()); }
        if kind.uses_shape() && self.shape.is_none() { self.shape = Some(ShapeSettings::default()); }
        if kind == GeneratorKind::FiberGlass && self.fiber.is_none() { self.fiber = Some(FiberSettings::default()); }
        if kind == GeneratorKind::MaskBuilder && self.builder.is_none() { self.builder = Some(MaskBuilder::default()); }
        if kind == GeneratorKind::DrippingRust && self.drip.is_none() { self.drip = Some(DripSettings::default()); }
    }

    /// Image resources the generator reads (the Mask Editor's textures).
    pub fn resources(&self) -> Vec<subcraft_core::ResourceId> {
        let mut out: Vec<subcraft_core::ResourceId> = match self.kind {
            GeneratorKind::MaskEditor => self.editor_settings().resources().collect(),
            GeneratorKind::GrayscaleConversion => self.shape_settings().texture.into_iter().collect(),
            _ => Vec::new(),
        };
        out.extend(self.painter.and_then(|p| p.custom_grunge));
        out
    }

    /// Whether this kind reads a baked map that an anchor input can replace.
    pub fn accepts_input(&self) -> bool {
        !matches!(self.kind, GeneratorKind::Directional | GeneratorKind::PositionGradient | GeneratorKind::MaskEditor | GeneratorKind::MaskBuilder | GeneratorKind::DrippingRust) && !self.kind.uses_shape()
    }

    /// Whether the micro effect is on and strong enough to change anything.
    /// The Mask Editor has no Micro controls: a micro effect kept from the kind it was switched
    /// from used to keep changing the layers below, with no way to turn it off.
    pub fn micro_active(&self) -> bool { self.kind != GeneratorKind::MaskEditor && !self.kind.uses_shape() && self.micro.is_some_and(|m| m.height() != 0.0) }

    /// Whether this kind reads curvature or occlusion, so micro details can add to it.
    pub fn accepts_micro_details(&self) -> bool {
        matches!(self.kind, GeneratorKind::Edges | GeneratorKind::FiberGlass | GeneratorKind::MaskBuilder | GeneratorKind::Cavity | GeneratorKind::AmbientOcclusion | GeneratorKind::Concave | GeneratorKind::MeshMap(MeshMapKind::Curvature | MeshMapKind::AmbientOcclusion))
    }

    /// The micro details in effect: on, non-zero and read by this kind.
    pub fn micro_details_active(&self) -> Option<MicroDetails> {
        self.micro_details.filter(|d| d.active() && self.accepts_micro_details())
    }

    /// Switch micro details on or off, keeping tuned values.
    pub fn set_micro_details_enabled(&mut self, on: bool) {
        match (&mut self.micro_details, on) {
            (Some(d), _) => d.enabled = on,
            (None, true) => self.micro_details = Some(MicroDetails { enabled: true, ..MicroDetails::default() }),
            (None, false) => {}
        }
    }

    /// Switch the micro effect on or off, keeping tuned values and starting from the per-kind defaults.
    pub fn set_micro_enabled(&mut self, on: bool) {
        match (&mut self.micro, on) {
            (Some(m), _) => m.enabled = on,
            (None, true) => self.micro = Some(MicroEffect::enabled_for(self.kind)),
            (None, false) => {}
        }
    }

    /// Approximate feature size as a percentage of the whole mesh's longest dimension.
    pub fn pattern_size(&self) -> f32 { 100.0 / self.noise.scale.max(0.01) }

    pub fn set_pattern_size(&mut self, percent: f32) {
        if percent.is_finite() { self.noise.scale = 100.0 / percent.clamp(1.0, 100.0); }
    }
}

/// ID Color Mask: selects the texels whose baked ID map color (`MeshMapKind::Id`) lies within
/// `tolerance` (Euclidean RGB distance) of any picked color. See ADR-0041.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IdColorMask {
    /// Picked ID colors, as stored in the baked map (raw values, never color-transformed).
    pub colors: Vec<[f32; 3]>,
    /// Maximum RGB distance still counted as a full match.
    pub tolerance: f32,
    /// Width of the falloff beyond `tolerance` (0 = hard edge). Painter's Hardness is
    /// `1 - softness`.
    pub softness: f32,
    /// Older projects' white-background switch; kept so they look the same (the Background
    /// setting replaces it in the UI).
    pub invert: bool,
    /// Painter's Output value: the gray written where colors match.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub output: f32,
    /// Painter's Background color: what unmatched texels hold.
    #[serde(default, skip_serializing_if = "SelectionBackground::is_default")]
    pub background: SelectionBackground,
    /// The ID map compared: the ID map or one of the additional ones (issue #733).
    #[serde(default = "id_map", skip_serializing_if = "is_id_map")]
    pub map: MeshMapKind,
}

fn id_map() -> MeshMapKind {
    MeshMapKind::Id
}
fn is_id_map(m: &MeshMapKind) -> bool {
    *m == MeshMapKind::Id
}

fn one() -> f32 {
    1.0
}
fn is_one(v: &f32) -> bool {
    *v == 1.0
}

/// Background of a Color Selection: what the effect writes where no picked color matches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionBackground {
    /// Unmatched texels keep the mask below.
    Transparent,
    #[default]
    Black,
    White,
    Gray,
}

impl SelectionBackground {
    pub const ALL: [Self; 4] = [Self::Transparent, Self::Black, Self::White, Self::Gray];
    pub fn label(self) -> &'static str {
        match self {
            Self::Transparent => "Transparent",
            Self::Black => "Black",
            Self::White => "White",
            Self::Gray => "Gray",
        }
    }
    pub fn is_default(&self) -> bool {
        *self == Self::Black
    }
    /// The gray value, `None` for transparent.
    pub fn value(self) -> Option<f32> {
        match self {
            Self::Transparent => None,
            Self::Black => Some(0.0),
            Self::White => Some(1.0),
            Self::Gray => Some(0.5),
        }
    }
}

impl Default for IdColorMask {
    fn default() -> Self {
        Self { colors: Vec::new(), tolerance: Self::DEFAULT_TOLERANCE, softness: 0.0, invert: false, output: 1.0, background: SelectionBackground::Black, map: MeshMapKind::Id }
    }
}

impl IdColorMask {
    pub const DEFAULT_TOLERANCE: f32 = 0.05;
    /// Upper bound on picked colors (keeps per-texel cost and file contents bounded).
    pub const MAX_COLORS: usize = 64;

    /// Parameters a project file may contain.
    pub fn valid(&self) -> bool {
        self.colors.len() <= Self::MAX_COLORS
            && self.colors.iter().flatten().all(|c| c.is_finite())
            && (0.0..=1.0).contains(&self.tolerance)
            && (0.0..=1.0).contains(&self.softness)
            && (0.0..=1.0).contains(&self.output)
            && self.map.is_id()
    }

    /// Adds a color unless an identical one is already picked. Returns whether it was added.
    pub fn add_color(&mut self, color: [f32; 3]) -> bool {
        if self.colors.len() >= Self::MAX_COLORS || self.colors.contains(&color) || color.iter().any(|c| !c.is_finite()) {
            return false;
        }
        self.colors.push(color);
        true
    }

    /// Removes the picked colors that select an ID map texel of color `rgb` (#774: Alt+click a
    /// part to take it out of the mask): every color within `tolerance` of it, or else the
    /// nearest one whose softness still reaches it. Returns whether any was removed.
    pub fn remove_matching(&mut self, rgb: [f32; 3]) -> bool {
        let dist = |c: &[f32; 3]| ((c[0] - rgb[0]).powi(2) + (c[1] - rgb[1]).powi(2) + (c[2] - rgb[2]).powi(2)).sqrt();
        let before = self.colors.len();
        self.colors.retain(|c| dist(c) > self.tolerance);
        if self.colors.len() < before {
            return true;
        }
        let reach = self.tolerance + self.softness;
        let nearest = self.colors.iter().enumerate().map(|(i, c)| (i, dist(c))).filter(|(_, d)| *d < reach).min_by(|a, b| a.1.total_cmp(&b.1));
        match nearest {
            Some((i, _)) => { self.colors.remove(i); true }
            None => false,
        }
    }

    /// Mask value 0..1 for one ID map texel (before `invert`): 1 within `tolerance` of the
    /// nearest picked color, falling smoothly to 0 over `softness`. No colors selects nothing.
    pub fn match_value(&self, rgb: [f32; 3]) -> f32 {
        let d2 = self
            .colors
            .iter()
            .map(|c| (c[0] - rgb[0]).powi(2) + (c[1] - rgb[1]).powi(2) + (c[2] - rgb[2]).powi(2))
            .fold(f32::INFINITY, f32::min);
        if !d2.is_finite() {
            return 0.0;
        }
        let d = d2.sqrt();
        if d <= self.tolerance {
            1.0
        } else if self.softness > 0.0 {
            let t = ((d - self.tolerance) / self.softness).clamp(0.0, 1.0);
            1.0 - t * t * (3.0 - 2.0 * t)
        } else {
            0.0
        }
    }

    /// Final value including `invert` (opaque backgrounds; see [`Self::value_coverage`]).
    pub fn value(&self, rgb: [f32; 3]) -> f32 {
        self.value_coverage(rgb).0
    }

    /// `(value, coverage)` for one ID map texel: `output` over the background by the match. A
    /// transparent background is the match as coverage (the mask below shows elsewhere).
    pub fn value_coverage(&self, rgb: [f32; 3]) -> (f32, f32) {
        let s = self.match_value(rgb);
        let (v, a) = match self.background.value() {
            Some(bg) => (bg + (self.output - bg) * s, 1.0),
            None => (self.output, s),
        };
        (if self.invert { 1.0 - v } else { v }, a)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MaskEffectKind {
    /// Additional paint raster (2 comps: value, alpha).
    Paint { image: TiledImage },
    /// Uniform or procedural grayscale fill through a projection.
    Fill { value: f32, procedural: Option<ProceduralParams>, projection: Projection },
    Generator(Generator),
    Levels(Levels),
    Filter(crate::Filter),
    Invert,
    /// Grayscale from an imported image through a projection: the image's alpha if it has one
    /// (a logo on a transparent background), else its brightness. The brightness goes through
    /// Balance / Contrast ([`balance_contrast`]; 0.5 and 0 change nothing), then Invert.
    Image { resource: subcraft_core::ResourceId, projection: Projection, invert: bool, balance: f32, contrast: f32 },
    /// Selection by baked ID map color (ADR-0041). Without a baked ID map it is black.
    IdColor(IdColorMask),
    /// Painter's Compare Mask: compares two operands (layers below, this layer, this mask or a
    /// constant) in one channel.
    Compare(CompareMask),
    /// Anchor point (ADR-0045): captures the mask evaluated up to here. Changes nothing itself.
    Anchor,
    /// Grayscale read from an anchor point below (a channel of a content anchor, or a mask
    /// anchor), premultiplied by its coverage, through optional Levels (Painter's reference
    /// sources carry their own). Unresolved references contribute nothing.
    AnchorRef { input: crate::anchor::AnchorInput, levels: Option<Levels> },
}

impl MaskEffectKind {
    pub fn label(&self) -> String {
        match self {
            MaskEffectKind::Paint { .. } => "Paint".into(),
            MaskEffectKind::Fill { .. } => "Fill".into(),
            MaskEffectKind::Generator(g) => format!("Generator ({})", g.kind.label()),
            MaskEffectKind::Levels(_) => "Levels".into(),
            MaskEffectKind::Filter(filter) => filter.label().into(),
            MaskEffectKind::Invert => "Invert".into(),
            MaskEffectKind::Image { .. } => "Image".into(),
            MaskEffectKind::IdColor(_) => "ID Color Mask".into(),
            MaskEffectKind::Compare(_) => "Compare Mask".into(),
            MaskEffectKind::Anchor => "Anchor Point".into(),
            MaskEffectKind::AnchorRef { .. } => "Anchor Reference".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MaskEffect {
    pub id: EffectId,
    pub name: String,
    pub visible: bool,
    pub blend: BlendMode,
    pub opacity: f32,
    pub kind: MaskEffectKind,
    /// Substance generator (Painter's custom generators): the graph whose mask output the
    /// effect's image is. Only on [`MaskEffectKind::Image`]; the image is re-rendered when the
    /// values or the baked mesh maps change. `None` for every other effect.
    pub graph: Option<Arc<crate::graph_material::GraphMaterial>>,
}

impl MaskEffect {
    pub fn new(kind: MaskEffectKind) -> Self {
        Self { id: EffectId::new(), name: kind.label(), visible: true, blend: BlendMode::Normal, opacity: 1.0, kind, graph: None }
    }

    /// Equality ignoring paint texels (dirty-region diffing: painted tiles are diffed instead).
    pub fn same_parameters(&self, other: &MaskEffect) -> bool {
        let kinds = match (&self.kind, &other.kind) {
            (MaskEffectKind::Paint { image: a }, MaskEffectKind::Paint { image: b }) => a.same_layout(b) && a.fill() == b.fill(),
            (a, b) => a == b,
        };
        kinds && self.id == other.id && self.visible == other.visible && self.blend == other.blend && self.opacity == other.opacity && self.graph == other.graph
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub enabled: bool,
    /// Paintable base raster (1 comp). Fill value 1 = white mask, 0 = black mask.
    pub base: TiledImage,
    pub effects: Vec<Arc<MaskEffect>>,
}

impl Mask {
    pub fn new(resolution: u32, white: bool) -> Self {
        let v = if white { 1.0 } else { 0.0 };
        Self { enabled: true, base: TiledImage::new(resolution, resolution, 1, [v; 4]), effects: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn micro_details_activity_and_kinds() {
        let mut g = Generator::new(GeneratorKind::Cavity);
        assert!(g.micro_details_active().is_none(), "off by default");
        g.set_micro_details_enabled(true);
        assert!(g.micro_details_active().is_some());
        g.micro_details.as_mut().unwrap().amount = 0.3;
        g.set_micro_details_enabled(false);
        assert!(g.micro_details_active().is_none());
        g.set_micro_details_enabled(true);
        assert_eq!(g.micro_details.unwrap().amount, 0.3, "tuned values survive the toggle");
        g.set_kind(GeneratorKind::Directional);
        assert!(g.micro_details_active().is_none(), "a kind without curvature or occlusion ignores it");
        g.set_kind(GeneratorKind::Edges);
        assert!(g.micro_details_active().is_some(), "and it is back with a kind that reads them");
        let d = g.micro_details.unwrap();
        assert!(MicroDetails { micro_normal: false, micro_height: false, ..d }.active() == false);
        assert!(MicroDetails { amount: f32::NAN, ..d }.active() == false);
        // The support covers the largest radius at 4096 plus the curvature stencil.
        assert_eq!(MicroDetails { ao_radius: 1.0, ..d }.support(), 65);
        assert_eq!(MicroDetails { ao_radius: 0.0, ..d }.support(), 3);
    }
    use super::*;

    #[test]
    fn levels_midtone_handle_sets_the_gamma_and_follows_the_input_handles() {
        let mut r = LevelsRange::default();
        assert!((r.midtone() - 0.5).abs() < 1e-6, "gamma 1: the midtone sits halfway");
        // The midtone maps to the output middle whatever the gamma.
        r.set_midtone(0.25);
        assert!((r.gamma - 2.0).abs() < 1e-4, "{}", r.gamma);
        assert!((r.apply(r.midtone(), true) - 0.5).abs() < 1e-4);
        r.set_midtone(0.8);
        assert!(r.gamma < 1.0);
        assert!((r.apply(0.8, true) - 0.5).abs() < 1e-3);
        // Moving the input handles keeps the gamma: the midtone moves with them.
        let g = r.gamma;
        r.drag(LevelsHandle::InLow, 0.2);
        assert_eq!(r.gamma, g);
        assert!(r.midtone() > 0.2 && r.midtone() < r.in_high);
        // The gamma stays in the slider's range at the ends.
        r.set_midtone(0.0);
        assert_eq!(r.gamma, LEVELS_GAMMA_MAX);
        r.set_midtone(10.0);
        assert_eq!(r.gamma, LEVELS_GAMMA_MIN);
        // Nothing to do on a collapsed range or a NaN.
        let before = r;
        r.set_midtone(f32::NAN);
        assert_eq!(r, before);
    }

    #[test]
    fn levels_handles_drag_in_order_and_grab_the_closest() {
        let mut r = LevelsRange::default();
        r.drag(LevelsHandle::InLow, 0.9);
        r.drag(LevelsHandle::InHigh, 0.5);
        assert!(r.in_low < r.in_high, "input handles keep their order: {r:?}");
        assert!((r.in_high - r.in_low - 0.01).abs() < 1e-5);
        r.drag(LevelsHandle::InHigh, 7.0);
        assert_eq!(r.in_high, 1.0);
        // Output handles may cross: an inverted ramp.
        r.drag(LevelsHandle::OutLow, 1.0);
        r.drag(LevelsHandle::OutHigh, 0.0);
        assert_eq!((r.out_low, r.out_high), (1.0, 0.0));

        let r = LevelsRange { in_low: 0.2, in_high: 0.8, ..LevelsRange::default() };
        assert_eq!(r.grab(&LevelsHandle::INPUT, 0.21, 0.03), Some(LevelsHandle::InLow));
        assert_eq!(r.grab(&LevelsHandle::INPUT, 0.52, 0.03), Some(LevelsHandle::Midtone));
        assert_eq!(r.grab(&LevelsHandle::INPUT, 0.79, 0.03), Some(LevelsHandle::InHigh));
        assert_eq!(r.grab(&LevelsHandle::INPUT, 0.35, 0.03), None, "too far from every handle");
        // Two output handles on one spot: the press side decides.
        let both = LevelsRange { out_low: 0.5, out_high: 0.5, ..LevelsRange::default() };
        assert_eq!(both.grab(&LevelsHandle::OUTPUT, 0.49, 0.03), Some(LevelsHandle::OutLow));
        assert_eq!(both.grab(&LevelsHandle::OUTPUT, 0.51, 0.03), Some(LevelsHandle::OutHigh));
    }

    #[test]
    fn uv_generators_have_their_math() {
        let s = ShapeSettings::default();
        assert!(s.valid());
        // Border distance: linear over `distance` pixels, eased by smoothness.
        let b = ShapeSettings { distance: 8.0, ..s };
        assert_eq!((b.border_value(0.0), b.border_value(4.0), b.border_value(20.0)), (0.0, 0.5, 1.0));
        let eased = ShapeSettings { smoothness: 1.0, ..b };
        assert!((eased.border_value(2.0) - 0.15625).abs() < 1e-6, "smoothstep(0.25)");
        // Checker: 8 cells; neighbouring cells alternate full and half colour; the border wins.
        let base = [0.8, 0.4, 0.2];
        let plain = ShapeSettings { grid_opacity: 0.0, ..s };
        assert_eq!(plain.checker_color_at([0.0625, 0.0625], base, 100.0), base);
        assert_eq!(plain.checker_color_at([0.1875, 0.0625], base, 100.0), [0.4, 0.2, 0.1]);
        assert_eq!(plain.checker_color_at([0.0625, 0.0625], base, 1.0), [1.0, 0.0, 0.0]);
        // Grid lines at full opacity are white, right at a cell edge.
        let lines = ShapeSettings { grid_opacity: 1.0, ..s };
        assert!(lines.checker_color_at([0.126, 0.0625], base, 100.0).iter().all(|v| (v - 1.0).abs() < 1e-6));
        // Island colours are stable, in range and differ between islands.
        let (c0, c1) = (s.island_color(0), s.island_color(1));
        assert!(c0 != c1 && c0 == s.island_color(0) && c0.iter().chain(&c1).all(|v| (0.0..=1.0).contains(v)));
        // Texel density: equal density is the middle colour, two octaves either way the ends.
        assert_eq!(ShapeSettings::density_position(1.0), 0.5);
        assert_eq!((ShapeSettings::density_position(0.25), ShapeSettings::density_position(4.0)), (0.0, 1.0));
        assert_eq!((s.density_color(0.0), s.density_color(0.5), s.density_color(1.0)), ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
        assert_eq!(s.density_color(0.25), [0.0, 0.5, 0.5]);
        for kind in [GeneratorKind::UvBorderDistance, GeneratorKind::UvChecker, GeneratorKind::UvTexelDensity] {
            assert!(kind.uses_shape() && Generator::new(kind).shape.is_some());
        }
        assert!(GeneratorKind::UvChecker.has_color() && !GeneratorKind::UvBorderDistance.has_color());
        assert_eq!(serde_json::to_string(&GeneratorKind::UvTexelDensity).unwrap(), "\"uv_texel_density\"");
        // Settings saved before these fields existed read with the defaults.
        let old: ShapeSettings = serde_json::from_str("{\"radius\":0.25}").unwrap();
        assert_eq!((old.radius, old.checker_tile, old.distance), (0.25, 8.0, 16.0));
    }

    /// QA 2026-11: switching a generator with a micro effect to Mask Editor (which has no Micro
    /// controls) kept the effect active on the layers below with no way to turn it off.
    #[test]
    fn a_generator_switched_to_ambient_occlusion_is_smooth() {
        // The effect menus add an Edge wear; switching it to AO must not keep the wear's breakup.
        let mut g = Generator::new(GeneratorKind::Edges);
        g.noise.seed = 42;
        g.invert = true;
        assert!(g.noise_amount > 0.0 && g.organic_breakup && g.painter.is_some());
        g.set_kind(GeneratorKind::AmbientOcclusion);
        let ao = Generator::new(GeneratorKind::AmbientOcclusion);
        assert_eq!(g.noise_amount, 0.0, "no breakup");
        assert!(!g.organic_breakup && g.painter.is_none() && g.edge_spread.is_none());
        assert_eq!((g.level, g.softness, g.noise.scale), (ao.level, ao.softness, ao.noise.scale), "the AO defaults");
        assert!(g.noise.seed == 42 && g.invert, "the seed and invert are kept");
        // Choosing the same kind again keeps the user's tuning.
        g.noise_amount = 0.2;
        g.set_kind(GeneratorKind::AmbientOcclusion);
        assert_eq!(g.noise_amount, 0.2);
        // Every way of adding an AO generator starts smooth.
        assert_eq!(Generator::new(GeneratorKind::AmbientOcclusion).noise_amount, 0.0);
        assert_eq!(Generator::new(GeneratorKind::MeshMap(subcraft_core::MeshMapKind::AmbientOcclusion)).noise_amount, 0.0);
    }

    #[test]
    fn a_mask_editor_never_applies_a_micro_effect_kept_from_another_kind() {
        let mut g = Generator::new(GeneratorKind::Cavity);
        g.set_micro_enabled(true);
        assert!(g.micro_active());
        g.set_kind(GeneratorKind::MaskEditor);
        assert!(!g.micro_active());
        g.set_kind(GeneratorKind::Cavity);
        assert!(g.micro_active(), "the tuned micro effect is back with the kind that has it");
        // The position / UV generators have no Micro controls either.
        g.set_kind(GeneratorKind::Distance3D);
        assert!(!g.micro_active());
    }

    #[test]
    fn position_and_uv_generators_have_their_math_and_settings() {
        let s = ShapeSettings::default();
        assert!(s.valid());
        // 3D Distance: white inside the offset, linear over the radius.
        let d = ShapeSettings { offset: 0.1, radius: 0.4, ..s };
        assert_eq!(d.distance_value(0.05), 1.0);
        assert!((d.distance_value(0.3) - 0.5).abs() < 1e-6);
        assert_eq!(d.distance_value(0.6), 0.0);
        // 3D Linear Gradient: the projection on start -> end, clamped.
        assert!((s.gradient_value([0.2, 0.25, 0.9], [0.5, 0.0, 0.5], [0.5, 1.0, 0.5]) - 0.25).abs() < 1e-6);
        assert_eq!(s.gradient_value([0.5, 1.5, 0.5], [0.5, 0.0, 0.5], [0.5, 1.0, 0.5]), 1.0);
        assert_eq!(s.gradient_value([0.5; 3], [0.5; 3], [0.5; 3]), 0.0, "a zero-length gradient");
        // UV Random Color: stable per island and seed, spread over 0..1.
        let v: Vec<f32> = (0..64).map(|i| s.island_value(i)).collect();
        assert_eq!(v[3], s.island_value(3));
        assert!(v.iter().all(|x| (0.0..1.0).contains(x)));
        assert!(v.iter().cloned().fold(0.0, f32::max) > 0.8 && v.iter().cloned().fold(1.0, f32::min) < 0.2);
        assert_ne!(ShapeSettings { seed: 2, ..s }.island_value(3), v[3]);
        // Safe rotation snaps to 45 degree steps.
        assert_eq!(ShapeSettings { rotation: 50.0, safe_rotation: true, ..s }.effective_rotation(), 45.0);
        assert_eq!(ShapeSettings { rotation: 50.0, ..s }.effective_rotation(), 50.0);
        assert!(!ShapeSettings { tile: 0.0, ..s }.valid());
        // Light angles round-trip with the direction vector.
        let dir = light_direction(30.0, 45.0);
        let (h, vert) = light_angles(dir);
        assert!((h - 30.0).abs() < 1e-3 && (vert - 45.0).abs() < 1e-3, "{h} {vert}");
        assert!((light_direction(0.0, 90.0)[1] - 1.0).abs() < 1e-6);
        // New kinds carry their settings; switching kind creates them; Grayscale Conversion
        // reports its image as a resource.
        let g = Generator::new(GeneratorKind::Distance3D);
        assert!(g.shape.is_some() && !g.accepts_input() && g.kind.label() == "3D Distance");
        let mut g = Generator::new(GeneratorKind::Edges);
        assert!(g.shape.is_none());
        g.set_kind(GeneratorKind::GrayscaleConversion);
        let id = subcraft_core::ResourceId::new();
        g.shape = Some(ShapeSettings { texture: Some(id), ..g.shape_settings() });
        assert_eq!(g.resources(), vec![id]);
        // Older generators (no shape field) read and write as before.
        let old = Generator::new(GeneratorKind::Directional);
        assert!(!serde_json::to_string(&old).unwrap().contains("shape"));
        assert_eq!(serde_json::to_string(&GeneratorKind::Distance3D).unwrap(), "\"distance_3d\"");
        assert_eq!(serde_json::to_string(&GeneratorKind::LinearGradient3D).unwrap(), "\"linear_gradient_3d\"");
    }

    #[test]
    fn levels_per_component_clamp_invert_and_auto() {
        let mut l = Levels::default();
        assert!(l.is_simple() && l.valid());
        assert_eq!(l.apply_rgb([0.2, 0.5, 0.9]), [0.2, 0.5, 0.9]);
        // RGB handles, then one component's own: red is halved after the master inversion.
        l.out_low = 1.0;
        l.out_high = 0.0;
        assert!((l.apply(0.25) - 0.75).abs() < 1e-6);
        l.set_component(Some(0), LevelsRange { out_high: 0.5, ..LevelsRange::default() });
        assert!(!l.is_simple());
        let v = l.apply_rgb([0.25, 0.25, 0.25]);
        assert!((v[0] - 0.375).abs() < 1e-6 && (v[1] - 0.75).abs() < 1e-6 && (v[2] - 0.75).abs() < 1e-6, "{v:?}");
        // The grayscale remap ignores the per-component handles.
        assert!((l.apply(0.25) - 0.75).abs() < 1e-6);
        // Back to the identity drops the per-component set.
        l.set_component(Some(0), LevelsRange::default());
        assert!(l.rgb.is_none());
        // Invert swaps the output handles of the chosen component.
        l.invert(None);
        assert_eq!((l.out_low, l.out_high), (0.0, 1.0));
        l.invert(Some(2));
        assert_eq!(l.component(Some(2)).out_low, 1.0);
        assert!((l.apply_rgb([0.2; 3])[2] - 0.8).abs() < 1e-6);
        // Clamp off extends the line past the input handles (HDR): in 0.2..0.6 -> out 0..1.
        let mut h = Levels { in_low: 0.2, in_high: 0.6, ..Levels::default() };
        assert_eq!(h.apply(0.8), 1.0);
        h.clamp = false;
        assert!((h.apply(0.8) - 1.5).abs() < 1e-6 && (h.apply(0.0) + 0.5).abs() < 1e-6);
        // Auto puts the input handles at the darkest and brightest input values.
        let mut a = Levels { gamma: 2.0, ..Levels::default() };
        a.auto(None, 0.1, 0.7);
        assert_eq!((a.in_low, a.in_high, a.gamma), (0.1, 0.7, 1.0));
        a.auto(None, 0.5, 0.5);
        assert_eq!(a.in_high, 0.7, "an empty range changes nothing");
        // JSON: defaults are skipped, so older files and older readers see the same object.
        assert_eq!(serde_json::to_string(&Levels::default()).unwrap(), r#"{"in_low":0.0,"in_high":1.0,"gamma":1.0,"out_low":0.0,"out_high":1.0}"#);
        let back: Levels = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        assert!(serde_json::from_str::<Levels>(r#"{"in_low":0.0,"in_high":1.0,"gamma":1.0,"out_low":0.0,"out_high":1.0}"#).unwrap().clamp);
    }

    #[test]
    fn compare_mask_holds_where_the_comparison_does_with_a_soft_edge() {
        let mut c = CompareMask { hardness: 1.0, ..CompareMask::default() };
        assert_eq!((c.channel, c.left, c.op, c.right), (subcraft_core::ChannelKind::Height, CompareOperand::ThisLayer, CompareOp::Greater, CompareOperand::LayersBelow));
        assert!(c.reads_layers() && c.valid());
        assert_eq!(c.eval(0.6, 0.5), 1.0);
        assert_eq!(c.eval(0.5, 0.5), 0.0, "strict");
        assert_eq!(c.eval(0.4, 0.5), 0.0);
        c.op = CompareOp::Lesser;
        assert_eq!((c.eval(0.4, 0.5), c.eval(0.6, 0.5)), (1.0, 0.0));
        c.op = CompareOp::Within;
        c.tolerance = 0.1;
        // Off the exact boundary: |0.6 - 0.5| is a hair above 0.1 in f32.
        assert_eq!((c.eval(0.58, 0.5), c.eval(0.45, 0.5), c.eval(0.7, 0.5)), (1.0, 1.0, 0.0));
        // Hardness 0.6: a linear edge 0.1 wide, centred on the boundary.
        c.op = CompareOp::Greater;
        c.hardness = 0.6;
        assert!((c.eval(0.5, 0.5) - 0.5).abs() < 1e-6);
        assert!((c.eval(0.525, 0.5) - 0.75).abs() < 1e-6);
        assert_eq!((c.eval(0.56, 0.5), c.eval(0.44, 0.5)), (1.0, 0.0));
        c.left = CompareOperand::ThisMask;
        c.right = CompareOperand::Constant;
        assert!(!c.reads_layers());
        assert!(!CompareMask { tolerance: 1.5, ..c }.valid());
    }

    #[test]
    fn color_selection_writes_output_over_its_background() {
        let mut id = IdColorMask::default();
        id.add_color([1.0, 0.0, 0.0]);
        let (hit, miss) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert_eq!((id.value_coverage(hit), id.value_coverage(miss)), ((1.0, 1.0), (0.0, 1.0)));
        id.output = 0.4;
        id.background = SelectionBackground::Gray;
        assert_eq!((id.value_coverage(hit), id.value_coverage(miss)), ((0.4, 1.0), (0.5, 1.0)));
        id.background = SelectionBackground::Transparent;
        assert_eq!((id.value_coverage(hit), id.value_coverage(miss)), ((0.4, 1.0), (0.4, 0.0)));
        // The legacy invert still gives older projects their white background.
        let old = IdColorMask { invert: true, ..IdColorMask { colors: vec![[1.0, 0.0, 0.0]], ..IdColorMask::default() } };
        assert_eq!((old.value(hit), old.value(miss)), (0.0, 1.0));
        assert!(!IdColorMask { output: 2.0, ..IdColorMask::default() }.valid());
        // Older files (no output / background) read as before; defaults are not written.
        let json = r#"{"colors":[[1.0,0.0,0.0]],"tolerance":0.05,"softness":0.0,"invert":false}"#;
        let back: IdColorMask = serde_json::from_str(json).unwrap();
        assert_eq!((back.output, back.background, back.map), (1.0, SelectionBackground::Black, MeshMapKind::Id));
        assert_eq!(serde_json::to_string(&back).unwrap(), json);
        // An additional ID map (issue #733) is written by name; another map kind is invalid.
        let id2 = IdColorMask { map: MeshMapKind::Id2, ..back.clone() };
        let text = serde_json::to_string(&id2).unwrap();
        assert!(text.contains("\"map\":\"id2\""), "{text}");
        assert_eq!(serde_json::from_str::<IdColorMask>(&text).unwrap(), id2);
        assert!(id2.valid() && !IdColorMask { map: MeshMapKind::Normal, ..back }.valid());
    }

    #[test]
    fn micro_effect_is_off_by_default_and_ticking_picks_the_kind_default() {
        for kind in [GeneratorKind::Edges, GeneratorKind::Cavity, GeneratorKind::Directional, GeneratorKind::Concave, GeneratorKind::PositionGradient, GeneratorKind::MeshMap(MeshMapKind::Curvature)] {
            let mut g = Generator::new(kind);
            assert!(g.micro.is_none() && !g.micro_active(), "{kind:?} defaults off");
            g.set_micro_enabled(true);
            let m = g.micro.unwrap();
            assert!(g.micro_active() && m.grain_follows);
            assert_eq!(m.direction, if kind == GeneratorKind::Edges { MicroDirection::Carve } else { MicroDirection::Raise });
            assert_eq!(m.height().signum(), m.direction.sign());
            // Unticking keeps the tuned values and turns the effect off.
            g.micro.as_mut().unwrap().amount = 0.9;
            g.set_micro_enabled(false);
            assert!(!g.micro_active() && g.micro.unwrap().amount == 0.9);
            g.set_micro_enabled(true);
            assert_eq!(g.micro.unwrap().amount, 0.9);
        }
        let mut g = Generator::new(GeneratorKind::Edges);
        g.set_micro_enabled(false);
        assert!(g.micro.is_none(), "unticking an untouched generator leaves it untouched");
    }

    #[test]
    fn painter_defaults_and_older_files() {
        let dirt = Generator::new(GeneratorKind::Cavity);
        // Dirt Level 0.75 (threshold 0.25), Dirt Contrast 0.39, Grunge Amount 0.52, Pattern size 16%,
        // Edges Masking 0, Grunge Floor 0.73, grunge map, Grain 0, Seed 1.
        assert_eq!((dirt.level, dirt.softness, dirt.noise_amount), (0.25, 0.61, 0.52));
        assert!((dirt.pattern_size() - 16.0).abs() < 1e-4 && dirt.noise.seed == 1 && dirt.offset == [0.0; 3]);
        assert_eq!(dirt.painter.unwrap().grunge_floor, 0.73);
        let pc = dirt.painter.unwrap();
        assert!(pc.grunge_map && pc.edges_masking == 0.0 && pc.grain == 0.0);
        let wear = Generator::new(GeneratorKind::Edges);
        // Owner's defaults: Wear Level 0.5, Wear Contrast 0, Grunge Amount 0.5, Pattern size 3%,
        // Variation 0.8, AO Masking 0, Curvature Weight 1, Edges Smoothness 0, Grunge map on.
        assert_eq!((wear.level, wear.softness, wear.noise_amount), (0.5, 1.0, 0.5));
        assert!((wear.pattern_size() - 3.0).abs() < 1e-4 && wear.edge_spread.unwrap().variation == 0.8);
        let pc = wear.painter.unwrap();
        assert!(pc.grunge_map && pc.ao_masking == 0.0 && pc.curvature_weight == 1.0 && pc.smoothness == 0.0);
        let ao = Generator::new(GeneratorKind::AmbientOcclusion);
        // Balance 0.53, Contrast 0, Breakup 0, Pattern size 12.5%, Seed 1, offsets 0.
        assert_eq!((ao.level, ao.softness, ao.noise_amount), (0.47, 1.0, 0.0));
        assert!((ao.pattern_size() - 12.5).abs() < 1e-4 && ao.noise.seed == 1 && ao.offset == [0.0; 3]);
        assert!(ao.painter.is_none() && ao.kind.uses_painter_names());
        assert_eq!(ao.kind.label(), "Ambient Occlusion");
        // Older files: no grunge_map field means the organic noise; false is not written.
        let old: PainterControls = serde_json::from_str(r#"{"edges_masking":0.5,"ao_masking":0,"curvature_weight":1,"smoothness":0,"grunge_scale":1}"#).unwrap();
        assert!(!old.grunge_map);
        assert!(!serde_json::to_string(&old).unwrap().contains("grunge_map"));
        let kind: GeneratorKind = serde_json::from_str("\"ambient_occlusion\"").unwrap();
        assert_eq!(kind, GeneratorKind::AmbientOcclusion);
    }


    #[test]
    fn mask_editor_remaps_match_hand_computed_values() {
        // Balance / Contrast: identity at 0.5 / 0, a ramp 1 - contrast wide centred on 1 - balance.
        for v in [0.0, 0.2, 0.5, 0.9, 1.0] { assert!((balance_contrast(v, 0.5, 0.0) - v).abs() < 1e-6); }
        assert!((balance_contrast(0.5, 0.5, 0.5) - 0.5).abs() < 1e-6);
        assert_eq!((balance_contrast(0.25, 0.5, 0.5), balance_contrast(0.75, 0.5, 0.5)), (0.0, 1.0));
        assert!((balance_contrast(0.375, 0.5, 0.5) - 0.25).abs() < 1e-6);
        // More balance = more white: balance 0.75 centres the ramp on 0.25.
        assert!((balance_contrast(0.25, 0.75, 0.5) - 0.5).abs() < 1e-6);
        assert_eq!((balance_contrast(0.399, 0.6, 1.0), balance_contrast(0.4, 0.6, 1.0)), (0.0, 1.0));
        // Contrast / Brightness: neutral at 0 / 0.
        for v in [0.0, 0.3, 1.0] { assert_eq!(contrast_brightness(v, 0.0, 0.0), v); }
        assert!((contrast_brightness(0.4, 0.5, 0.0) - 0.3).abs() < 1e-6);
        assert!((contrast_brightness(0.1, -0.5, 0.0) - 0.3).abs() < 1e-6);
        assert!((contrast_brightness(0.4, 0.5, 0.1) - 0.4).abs() < 1e-6);
        assert_eq!((contrast_brightness(0.49, 1.0, 0.0), contrast_brightness(0.51, 1.0, 0.0), contrast_brightness(0.2, -1.0, 0.0)), (0.0, 1.0, 0.5));
        assert_eq!(contrast_brightness(0.9, 0.0, 0.5), 1.0, "clamped");
        // Curvature modes around the flat 0.5.
        let modes = |c| CurvatureMode::ALL.map(|m| m.extract(c));
        assert_eq!(modes(0.5), [0.0, 0.0, 0.0, 0.5]);
        assert_eq!(modes(0.75), [0.5, 0.0, 0.5, 0.75]);
        assert_eq!(modes(0.25), [0.0, 0.5, 0.5, 0.25]);
        assert_eq!(modes(1.0), [1.0, 0.0, 1.0, 1.0]);
        // Grayscale conversions of (0.8, 0.4, 0.2).
        let c = [0.8, 0.4, 0.2];
        let got = GrayscaleType::ALL.map(|g| g.convert(c));
        let want = [0.5, 0.2126 * 0.8 + 0.7152 * 0.4 + 0.0722 * 0.2, 1.4 / 3.0, 0.8, 0.2, 0.8, 0.4, 0.2];
        for (g, w) in got.iter().zip(want) { assert!((g - w).abs() < 1e-6, "{got:?}"); }
    }

    #[test]
    fn mask_editor_groups_shape_their_maps() {
        let ed = MaskEditor::default();
        assert!(ed.valid() && ed.blur_radius() == 0.0);
        // Defaults: only the curvature edges contribute; the global remap is the identity.
        assert_eq!((ed.curvature.opacity, ed.occlusion.opacity, ed.thickness.opacity, ed.texture.opacity, ed.world_normal.opacity, ed.position.opacity), (1.0, 0.0, 0.0, 0.0, 0.0, 0.0));
        for v in [0.0, 0.3, 1.0] { assert!((ed.finish(v) - v).abs() < 1e-6); }
        assert!((MaskEditor { global_invert: true, ..ed }.finish(0.3) - 0.7).abs() < 1e-6);
        assert_eq!(MaskEditor { global_contrast: 1.0, global_balance: 0.7, ..ed }.finish(0.31), 1.0);
        assert_eq!(ed.curvature.shape(0.75), 0.5);
        assert_eq!(EditorCurvature { invert: true, mode: CurvatureMode::Cavities, ..ed.curvature }.shape(0.25), 0.5);
        assert!((EditorOcclusion { invert: true, ..ed.occlusion }.shape(0.2) - 0.8).abs() < 1e-6);
        assert!((EditorThickness { contrast: 0.5, brightness: 0.1, ..ed.thickness }.shape(0.4) - 0.4).abs() < 1e-6);
        // Textures: conversion, contrast, brightness, invert; tiling keeps the aspect on request.
        let t = EditorTexture { grayscale: GrayscaleType::Red, contrast: 0.5, invert: true, ..EditorTexture::default() };
        assert!((t.shape([0.4, 0.9, 0.9]) - 0.7).abs() < 1e-6);
        assert_eq!(EditorTexture { scale: 3.0, ..t }.tiling(512, 256), [3.0, 3.0]);
        assert_eq!(EditorTexture { scale: 3.0, non_square: true, ..t }.tiling(512, 256), [3.0, 6.0]);
        assert_eq!((EditorTexture { triplanar_contrast: 0.0, ..t }.triplanar_sharpness(), EditorTexture { triplanar_contrast: 0.5, ..t }.triplanar_sharpness()), (1.0, 2.0));
        assert!(EditorTexture { triplanar_contrast: 1.0, ..t }.triplanar_sharpness().is_finite());
        // Directions: the three gradients blend in order, each by its amount, with the plain
        // "normal" blend standing in for the compositor's.
        let normal = |_: BlendMode, _: f32, v: f32| v;
        let d = EditorDirections::default();
        assert_eq!(d.shape([0.1, 0.8, 0.3], normal), 0.8, "Top To Bottom only by default");
        let mix = EditorDirections { axes: [EditorDirection { amount: 1.0, ..Default::default() }, EditorDirection { amount: 0.5, invert: true, ..Default::default() }, EditorDirection::default()], ..d };
        // X fully: 0.1; then half of inverted Y (0.2): 0.15.
        assert!((mix.shape([0.1, 0.8, 0.3], normal) - 0.15).abs() < 1e-6);
        let multiply = |m: BlendMode, below: f32, v: f32| if m == BlendMode::Multiply { below * v } else { v };
        let both = EditorDirections { axes: [EditorDirection { amount: 1.0, ..Default::default() }, EditorDirection { amount: 1.0, blend: BlendMode::Multiply, ..Default::default() }, EditorDirection::default()], brightness: 0.1, invert: true, ..d };
        // 0.5 * 0.8 = 0.4, + 0.1 brightness, inverted.
        assert!((both.shape([0.5, 0.8, 0.0], multiply) - 0.5).abs() < 1e-6);
        // Out-of-range values are rejected; resources lists the texture images.
        assert!(!MaskEditor { global_blur: 40.0, ..ed }.valid() && !MaskEditor { thickness: EditorThickness { contrast: 2.0, ..ed.thickness }, ..ed }.valid());
        assert!(!MaskEditor { texture2: EditorTexture { scale: 0.0, ..ed.texture2 }, ..ed }.valid());
        assert_eq!(MaskEditor { global_blur: f32::NAN, ..ed }.blur_radius(), 0.0);
        let id = subcraft_core::ResourceId::new();
        let with = MaskEditor { texture2: EditorTexture { resource: Some(id), ..ed.texture2 }, ..ed };
        assert_eq!(with.resources().collect::<Vec<_>>(), vec![id]);
        assert_eq!(ed.resources().count(), 0);
    }

    #[test]
    fn mask_editor_generator_defaults_and_serialization() {
        let g = Generator::new(GeneratorKind::MaskEditor);
        assert_eq!(g.kind.label(), "Mask Editor");
        assert_eq!(g.editor, Some(MaskEditor::default()));
        assert!(!g.accepts_input() && g.noise_amount == 0.0 && g.editor_blur() == 0.0);
        assert_eq!(serde_json::from_str::<GeneratorKind>("\"mask_editor\"").unwrap(), GeneratorKind::MaskEditor);
        // Other kinds carry no editor and write none, so older projects serialize unchanged.
        let dirt = Generator::new(GeneratorKind::Cavity);
        assert!(dirt.editor.is_none() && !serde_json::to_string(&dirt).unwrap().contains("editor"));
        // Round trip, and a file written before a setting existed takes the default for it.
        let mut tuned = g;
        let ed = tuned.editor.as_mut().unwrap();
        ed.global_blur = 6.0;
        ed.occlusion = EditorOcclusion { opacity: 0.7, invert: true, blend: BlendMode::Multiply, balance: 0.6, contrast: 0.2 };
        ed.position.axes[2].amount = 0.4;
        ed.texture.resource = Some(subcraft_core::ResourceId::new());
        let json = serde_json::to_string(&tuned).unwrap();
        assert_eq!(serde_json::from_str::<Generator>(&json).unwrap(), tuned);
        assert_eq!(tuned.editor_blur(), 6.0);
        let sparse: MaskEditor = serde_json::from_str(r#"{"global_balance":0.7,"curvature":{"opacity":0.25}}"#).unwrap();
        assert_eq!(sparse, MaskEditor { global_balance: 0.7, curvature: EditorCurvature { opacity: 0.25, ..Default::default() }, ..Default::default() });
        // A Mask Editor that lost its settings (a hand-edited file) behaves as the default one.
        assert_eq!(Generator { editor: None, ..g }.editor_settings(), MaskEditor::default());
    }

    #[test]
    fn micro_height_is_bounded_and_ignores_bad_amounts() {
        let m = MicroEffect { enabled: true, amount: 5.0, direction: MicroDirection::Carve, grain_follows: true };
        assert_eq!(m.height(), -MicroEffect::MAX_HEIGHT);
        assert_eq!(MicroEffect { amount: f32::NAN, ..m }.height(), 0.0);
        assert_eq!(MicroEffect { enabled: false, ..m }.height(), 0.0);
    }

    #[test]
    fn id_color_match_respects_tolerance_softness_and_invert() {
        let mut m = IdColorMask::default();
        assert_eq!(m.value([0.5, 0.5, 0.5]), 0.0, "no picked colors selects nothing");
        assert!(m.add_color([0.9, 0.3, 0.3]));
        assert!(!m.add_color([0.9, 0.3, 0.3]), "duplicates are ignored");
        assert_eq!(m.value([0.9, 0.3, 0.3]), 1.0);
        assert_eq!(m.value([0.9, 0.34, 0.3]), 1.0, "0.04 is within the default 0.05 tolerance");
        assert_eq!(m.value([0.9, 0.36, 0.3]), 0.0, "0.06 is outside, hard edge");
        m.softness = 0.1;
        let half = m.value([0.9, 0.4, 0.3]); // d = 0.1: halfway through the falloff
        assert!((half - 0.5).abs() < 1e-4, "{half}");
        assert_eq!(m.value([0.9, 0.46, 0.3]), 0.0);
        m.invert = true;
        assert_eq!(m.value([0.9, 0.3, 0.3]), 0.0);
        assert!(m.valid());
        m.tolerance = 2.0;
        assert!(!m.valid());
    }

    #[test]
    fn curvature_detail_round_trips_and_older_generators_read_as_none() {
        let mut g = Generator::new(GeneratorKind::MeshMap(MeshMapKind::Curvature));
        let plain = serde_json::to_string(&g).unwrap();
        assert!(!plain.contains("\"curvature\":"), "absent settings are not written: {plain}");
        assert_eq!(serde_json::from_str::<Generator>(&plain).unwrap().curvature, None);
        g.curvature = Some(CurvatureDetail { mode: CurvatureDetailMode::Cavities, fine: 0.5, medium: 1.25, coarse: 0.75 });
        let back: Generator = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back, g);
        assert!(CurvatureDetail::default().is_identity() && !back.curvature.unwrap().is_identity());
    }

    #[test]
    fn fiber_glass_and_mask_builder_generators_have_their_settings_and_round_trip() {
        let fiber = Generator::new(GeneratorKind::FiberGlass);
        let edges = Generator::new(GeneratorKind::Edges);
        // The same wear model and defaults as Edge wear, plus the weave.
        assert_eq!(fiber.fiber_base(), edges);
        assert!(fiber.kind.is_edge_wear() && fiber.fiber == Some(FiberSettings::default()) && fiber.fiber_settings().valid());
        assert!(fiber.accepts_input() && fiber.accepts_micro_details());
        let builder = Generator::new(GeneratorKind::MaskBuilder);
        assert!(builder.builder == Some(MaskBuilder::default()) && builder.builder_settings().valid() && !builder.accepts_input());
        for g in [fiber, builder] {
            let json = serde_json::to_string(&g).unwrap();
            assert_eq!(serde_json::from_str::<Generator>(&json).unwrap(), g);
        }
        // Other kinds do not write the new keys, and switching kinds creates the settings.
        let json = serde_json::to_string(&edges).unwrap();
        assert!(!json.contains("fiber") && !json.contains("builder"));
        let mut g = edges;
        g.set_kind(GeneratorKind::MaskBuilder);
        assert!(g.builder.is_some() && (g.level, g.softness, g.noise_amount) == (0.5, 1.0, 0.0));
        g.set_kind(GeneratorKind::FiberGlass);
        assert!(g.fiber.is_some() && g.edge_spread.is_some());
        assert_eq!(serde_json::to_value(GeneratorKind::FiberGlass).unwrap(), "fiber_glass");
        assert_eq!(serde_json::to_value(GeneratorKind::MaskBuilder).unwrap(), "mask_builder");
    }

    #[test]
    fn dripping_rust_has_its_settings_and_round_trips() {
        let g = Generator::new(GeneratorKind::DrippingRust);
        assert!(g.drip == Some(DripSettings::default()) && g.drip_settings().valid() && g.axis == GradientAxis::Y);
        assert!(!g.accepts_input() && !g.accepts_micro_details() && !g.kind.is_edge_wear() && !g.kind.uses_shape());
        assert_eq!(GeneratorKind::DrippingRust.label(), "Dripping Rust");
        assert_eq!(serde_json::to_value(GeneratorKind::DrippingRust).unwrap(), "dripping_rust");
        let mut edited = g;
        edited.drip = Some(DripSettings { contrast: 0.9, intensity: 0.2, smoothness: 0.7, length: 0.6 });
        let json = serde_json::to_string(&edited).unwrap();
        assert_eq!(serde_json::from_str::<Generator>(&json).unwrap(), edited);
        // A file with only some of the keys reads the rest as the defaults; other kinds write none.
        let part: DripSettings = serde_json::from_str(r#"{"length":0.5}"#).unwrap();
        assert_eq!(part, DripSettings { length: 0.5, ..DripSettings::default() });
        let mut other = Generator::new(GeneratorKind::Cavity);
        assert!(!serde_json::to_string(&other).unwrap().contains("drip") && other.drip_settings() == DripSettings::default());
        other.set_kind(GeneratorKind::DrippingRust);
        assert!(other.drip.is_some());
        for bad in [f32::NAN, -0.1, 1.5] {
            assert!(!DripSettings { smoothness: bad, ..DripSettings::default() }.valid());
        }
    }

    #[test]
    fn mask_builder_shaping_and_fibre_reach() {
        // Range 1, Contrast 0 is the map itself; Range keeps the top share; Range 0 nothing.
        assert_eq!(MaskBuilder::ranged(0.37, 1.0, 0.0, false), 0.37);
        assert_eq!(MaskBuilder::ranged(0.4, 0.5, 0.0, false), 0.0);
        assert!((MaskBuilder::ranged(0.75, 0.5, 0.0, false) - 0.5).abs() < 1e-6);
        assert_eq!(MaskBuilder::ranged(1.0, 0.0, 0.0, false), 0.0);
        assert_eq!((MaskBuilder::ranged(0.49, 0.5, 1.0, false), MaskBuilder::ranged(0.51, 0.5, 1.0, false)), (0.0, 1.0));
        assert_eq!(MaskBuilder::ranged(0.37, 1.0, 0.0, true), 0.63);
        // Top is +Y, Front +X, Right +Z.
        let side = |i: usize| MaskBuilder { normal: std::array::from_fn(|k| if k == i { 1.0 } else { 0.0 }), ..MaskBuilder::default() };
        for (i, n) in [[0.0, 1.0, 0.0], [0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]].into_iter().enumerate() {
            assert_eq!(side(i).facing(n), 1.0);
            assert_eq!(side(i).facing(n.map(|c: f32| -c)), 0.0);
        }
        // Level 0.5, Contrast 0 leaves the sum alone; more Level gives more mask.
        assert_eq!(MaskBuilder::finish(0.3, 0.5, 1.0), 0.3);
        assert!(MaskBuilder::finish(0.3, 0.8, 1.0) > 0.3 && MaskBuilder::finish(1.7, 0.5, 1.0) == 1.0);
        assert!(!MaskBuilder { ao_range: f32::NAN, ..MaskBuilder::default() }.valid() && !MaskBuilder { grunge_scale: 0.0, ..MaskBuilder::default() }.valid());
        // Fibres: gaps never run out, strand tops the furthest, nothing at amount 0.
        let f = FiberSettings::default();
        assert_eq!(f.fringe_reach(0.0), 0.0);
        assert!(f.fringe_reach(1.0) > f.fringe_reach(0.5) && f.fringe_reach(1.0) < 1.0);
        assert_eq!(FiberSettings { amount: 0.0, ..f }.fringe_reach(1.0), 0.0);
        assert_eq!((f.fray(1.0, 0.0), f.fray(0.0, 1.0)), (1.0, 0.0));
        assert!(f.fray(0.5, 1.0) > f.fray(0.5, 0.0));
        assert!(!FiberSettings { scale: 1.0, ..f }.valid() && !FiberSettings { amount: f32::NAN, ..f }.valid());
    }

    #[test]
    fn mesh_map_channels_default_to_red_and_stay_out_of_older_files() {
        let mut g = Generator::new(GeneratorKind::MeshMap(MeshMapKind::Id));
        assert_eq!(g.mesh_map_channels(), [true, false, false]);
        assert!(!serde_json::to_string(&g).unwrap().contains("map_channels"), "absent unless set");
        assert_eq!(g.mesh_map_value([0.2, 0.9, 0.5]), 0.2);
        g.map_channels = Some([false, true, true]);
        assert_eq!(g.mesh_map_value([0.2, 0.9, 0.5]), 0.9);
        let back: Generator = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert_eq!(back.map_channels, Some([false, true, true]));
        g.map_channels = Some([false; 3]);
        assert_eq!(g.mesh_map_value([0.2, 0.9, 0.5]), 0.0);
        // Grayscale maps read their one value whatever is set.
        g.kind = GeneratorKind::MeshMap(MeshMapKind::Thickness);
        assert_eq!(g.mesh_map_value([0.7, 0.7, 0.7]), 0.7);
    }
}

#[cfg(test)]
mod id_color_remove_tests {
    use super::IdColorMask;

    #[test]
    fn remove_matching_takes_out_the_colors_that_select_a_texel() {
        let mut m = IdColorMask { colors: vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.98, 0.01, 0.0]], ..Default::default() };
        assert!(m.remove_matching([1.0, 0.0, 0.0]), "both reds are within tolerance");
        assert_eq!(m.colors, vec![[0.0, 1.0, 0.0]]);
        assert!(!m.remove_matching([0.0, 0.0, 1.0]), "a color that is not selected changes nothing");
        assert_eq!(m.colors.len(), 1);
        // Reached only through softness: the nearest one goes.
        let mut soft = IdColorMask { colors: vec![[0.5, 0.5, 0.5], [0.6, 0.5, 0.5]], tolerance: 0.01, softness: 0.2, ..Default::default() };
        assert!(soft.remove_matching([0.62, 0.5, 0.5]));
        assert_eq!(soft.colors, vec![[0.5, 0.5, 0.5]]);
    }
}
