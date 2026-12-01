//! Progressive GPU path tracing for the 3D view's Rendering mode (ADR-0001: wgpu compute; the
//! graphics library has no hardware ray tracing).
//!
//! Geometry is the session's SAH BVH flattened exactly as for the GPU baker (`ray_bake`); it is
//! uploaded only when the geometry key changes. Material channels are packed per material slot
//! into three `rgba16float` texture arrays by a compute pass, re-packed only for slots whose
//! composite was uploaded since (painting refreshes the image without touching the BVH).
//!
//! Samples accumulate while nothing that affects the image changes and restart otherwise.
//! Each frame dispatches as many one-sample passes as fit [`PathTraceSettings::frame_budget_ms`]
//! (measured, so the window never freezes), then the edge-aware denoiser and the display pass
//! write the viewport's ordinary [`RenderTarget`].

use std::collections::BTreeSet;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use egui_wgpu::wgpu;
use glam::Mat4;
use subcraft_core::ChannelKind;
use subcraft_mesh::{Bvh, Mesh};

use crate::material::{ChannelTexture, GpuMaterial};
use crate::target::RenderTarget;
use crate::{EnvironmentParams, ViewParams};

/// Most one-sample passes in one frame (also the number of parameter slots).
const MAX_PASSES: u32 = 64;
const STACK_DEPTH: usize = 64;
/// Largest packed material texture, and the memory the three arrays may take together.
const MAX_TEXTURE: u32 = 2048;
const TEXTURE_BUDGET: u64 = 768 << 20;
/// Channels the packer reads, in binding order 1..=6.
const PACKED: [ChannelKind; 6] = [
    ChannelKind::BaseColor,
    ChannelKind::Roughness,
    ChannelKind::Metallic,
    ChannelKind::Normal,
    ChannelKind::Emissive,
    ChannelKind::Height,
];
const ARRAY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The ground disc of the Rendering mode (Painter's Viewer settings > Ground).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundSettings {
    /// Added to the default position (centred under the model, at the bottom of its bounds).
    pub offset: [f32; 3],
    /// Color of the glossy reflection on the ground (black = a plain diffuse floor).
    pub reflectivity: [f32; 3],
    /// Sharpness of that reflection, 0 (blurry) .. 1 (mirror).
    pub glossiness: f32,
    /// How dark the key light's shadow is on the ground, 0 (none) .. 1 (full).
    pub shadow_intensity: f32,
    /// Whether the ground shows when seen from underneath.
    pub visible_from_below: bool,
}

impl Default for GroundSettings {
    fn default() -> Self {
        Self { offset: [0.0; 3], reflectivity: [0.0; 3], glossiness: 0.5, shadow_intensity: 1.0, visible_from_below: true }
    }
}

/// Firefly clamp: indirect environment samples brighter than this are scaled down.
pub const FIREFLY_CLAMP: f32 = 20.0;

/// User settings of the Rendering mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathTraceSettings {
    /// Indirect bounces after the first hit.
    pub max_bounces: u32,
    /// Accumulation stops here (0 = never).
    pub max_samples: u32,
    /// Samples always taken before the time limit may stop the render.
    pub min_samples: u32,
    /// Tracing time (seconds, counting only frames that traced) after which accumulation stops
    /// (0 = no limit).
    pub max_time_s: f32,
    pub denoise: bool,
    /// Gray ground disc under the model (contact shadows, floor bounce light).
    pub ground: bool,
    pub ground_settings: GroundSettings,
    /// Clamp rare very bright indirect samples (fireflies) at [`FIREFLY_CLAMP`].
    pub firefly_filter: bool,
    /// Solid color camera rays see where they miss the model, instead of the view's background.
    pub clear_color: Option<[f32; 3]>,
    /// No new samples while paused; the current image stays.
    pub paused: bool,
    /// GPU time per frame spent on samples.
    pub frame_budget_ms: f32,
    /// Depth of field: lens size, 0 (pinhole, everything sharp) to 1 (lens radius 12% of the
    /// model's diagonal). The viewport passes the camera's Aperture (with Depth of field on).
    pub depth_of_field: f32,
    /// Distance from the camera, in scene units, that is sharp; 0 = the model's centre.
    pub focus: f32,
    /// Sample the HDRI by brightness (importance sampling with MIS): far less noise from small
    /// bright lights such as the sun. Off only for comparisons.
    pub environment_sampling: bool,
    /// Trace with the full shader even when the scene needs only a lean variant (tests compare
    /// the two; see `TraceVariant`).
    pub full_shader: bool,
}

impl Default for PathTraceSettings {
    fn default() -> Self {
        Self {
            max_bounces: 4,
            max_samples: 1024,
            min_samples: 0,
            max_time_s: 0.0,
            denoise: true,
            ground: true,
            ground_settings: GroundSettings::default(),
            firefly_filter: true,
            clear_color: None,
            paused: false,
            frame_budget_ms: 20.0,
            depth_of_field: 0.0,
            focus: 0.0,
            environment_sampling: true,
            full_shader: false,
        }
    }
}

/// Geometry of the frame: the session's mesh, its BVH and a key that changes with the geometry.
pub struct PathTraceScene<'a> {
    pub mesh: &'a Mesh,
    pub bvh: &'a Bvh,
    pub key: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PathTraceStatus {
    pub samples: u32,
    pub max_samples: u32,
    /// Samples per pixel per second over the last frame that traced.
    pub samples_per_second: f32,
    /// Passes dispatched this frame.
    pub passes: u32,
    /// Tracing time since the image last restarted (seconds) and the limit (0 = none).
    pub elapsed_s: f32,
    pub max_time_s: f32,
    /// Resolution of the traced image (it may be smaller than asked when the GPU's buffers
    /// cannot hold the full size).
    pub size: [u32; 2],
    /// Accumulation stopped: the sample or the time limit was reached.
    pub done: bool,
    /// The last traced frame used the full shader (some material has an extended channel)
    /// rather than the lean one.
    pub full_shader: bool,
}

impl PathTraceStatus {
    pub fn converged(&self) -> bool {
        self.done || (self.max_samples > 0 && self.samples >= self.max_samples)
    }
}

/// Distance between per-pass parameter blocks in one uniform buffer: the block size rounded up to
/// the device's dynamic-offset alignment (offsets that are not a multiple are a validation error).
fn uniform_stride(size: u64, alignment: u64) -> u64 {
    let alignment = alignment.max(1);
    size.div_ceil(alignment) * alignment
}

/// Whether accumulation should stop: the sample limit is reached, or the time limit is and the
/// minimum sample count is done.
pub fn render_done(settings: &PathTraceSettings, samples: u32, elapsed_s: f32) -> bool {
    let by_samples = settings.max_samples > 0 && samples >= settings.max_samples;
    let by_time = settings.max_time_s > 0.0 && elapsed_s >= settings.max_time_s && samples >= settings.min_samples;
    by_samples || by_time
}

/// `Err` with a message for the user when the device lacks what the path tracer needs.
pub fn check_support(device: &wgpu::Device) -> Result<(), String> {
    if crate::caps::safe_mode() { return Err("Path tracing is off in safe mode (SubCraft did not start cleanly last time). Restart normally to use it.".into()); }
    let l = device.limits();
    let mut missing = Vec::new();
    if l.max_storage_buffers_per_shader_stage < 8 {
        missing.push(format!("8 storage buffers per shader (this GPU: {})", l.max_storage_buffers_per_shader_stage));
    }
    if l.max_storage_textures_per_shader_stage < 3 {
        missing.push(format!("3 storage textures per shader (this GPU: {})", l.max_storage_textures_per_shader_stage));
    }
    if l.max_compute_invocations_per_workgroup < 64 || l.max_compute_workgroup_size_x < 8 || l.max_compute_workgroup_size_y < 8 {
        missing.push("8x8 compute workgroups".to_string());
    }
    if l.max_bind_groups < 2 || l.max_sampled_textures_per_shader_stage < 7 {
        missing.push("2 bind groups with 7 textures".to_string());
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("Path tracing needs GPU compute support this adapter lacks: {}", missing.join(", ")))
    }
}

/// Trace resolution whose per-pixel buffers (16 bytes per pixel) fit `max_buffer` bytes: `size`
/// scaled down with its aspect kept (the view stretches it, like the resolution setting).
pub fn fit_trace_size(size: [u32; 2], max_buffer: u64) -> [u32; 2] {
    let pixels = size[0] as u64 * size[1] as u64;
    let max_pixels = (max_buffer / 16).max(1);
    if pixels <= max_pixels {
        return size;
    }
    let scale = (max_pixels as f64 / pixels as f64).sqrt() * 0.999;
    size.map(|s| ((s as f64 * scale).floor() as u32).max(1))
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TraceParams {
    inv_view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    light_dir: [f32; 4],
    light_color: [f32; 4],
    background: [f32; 4],
    ground: [f32; 4],
    horizon: [f32; 4],
    zenith: [f32; 4],
    lights: [f32; 4],
    env: [f32; 4],
    floor: [f32; 4],
    size: [u32; 4],
    misc: [u32; 4],
    ground_look: [f32; 4],
    ground_misc: [f32; 4],
    clear: [f32; 4],
    /// Background behind the model: environment opacity, blur, last HDRI mip level, 1 = sample
    /// the HDRI by importance.
    view_env: [f32; 4],
    /// Thin lens: radius, focus distance (world), 0, 0.
    lens: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
}

/// Importance-sampling tables of an equirectangular HDRI (luminance x sin(latitude)), as one
/// float array: `[w, h, total, 0]`, the marginal CDF over rows (h + 1), the conditional CDF of
/// each row (h x (w + 1)), then the function itself (h x w). An all-black image samples
/// uniformly.
pub fn environment_cdf(width: u32, height: u32, rgba: &[f32]) -> Vec<f32> {
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let lum: Vec<f32> = (0..w * h)
        .map(|t| {
            let i = t * 4;
            let l = if i + 2 < rgba.len() { 0.2126 * rgba[i] + 0.7152 * rgba[i + 1] + 0.0722 * rgba[i + 2] } else { 0.0 };
            if l.is_finite() { l.max(0.0) } else { 0.0 }
        })
        .collect();
    // Each texel takes at least a quarter of its brightest neighbour (wrapping around in x): the
    // shader looks the map up with bilinear filtering, so a sun bleeds into the texels around it,
    // and without this those rare hits would be fireflies (a quarter: the mean of that bleed).
    let mut func = vec![0.0f32; w * h];
    for y in 0..h {
        let sin = ((y as f32 + 0.5) / h as f32 * std::f32::consts::PI).sin();
        for x in 0..w {
            let mut m = 0.0f32;
            for yy in y.saturating_sub(1)..(y + 2).min(h) {
                for dx in [w - 1, 0, 1] {
                    m = m.max(lum[yy * w + (x + dx) % w]);
                }
            }
            let m = lum[y * w + x].max(0.25 * m);
            func[y * w + x] = (m + 1e-6) * sin.max(1e-4);
        }
    }
    let mut out = Vec::with_capacity(4 + h + 1 + h * (w + 1) + w * h);
    let rows: Vec<f64> = (0..h).map(|y| func[y * w..(y + 1) * w].iter().map(|&v| v as f64).sum()).collect();
    let total: f64 = rows.iter().sum();
    out.extend([w as f32, h as f32, total as f32, 0.0]);
    let mut acc = 0.0f64;
    out.push(0.0);
    for r in &rows {
        acc += r;
        out.push((acc / total) as f32);
    }
    for y in 0..h {
        let mut acc = 0.0f64;
        out.push(0.0);
        for x in 0..w {
            acc += func[y * w + x] as f64;
            out.push((acc / rows[y]) as f32);
        }
    }
    out.extend_from_slice(&func);
    out
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DisplayParams {
    size: [u32; 4],
    look: [f32; 4],
}

/// Everything that changes the traced image (display-only settings are not in here).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Signature {
    view: Mat4,
    proj: Mat4,
    light: [f32; 8],
    environment: EnvironmentParams,
    environment_intensity: f32,
    height_scale: f32,
    background: [f32; 3],
    size: [u32; 2],
    bounces: u32,
    ground: bool,
    ground_settings: GroundSettings,
    firefly_filter: bool,
    clear_color: Option<[f32; 3]>,
    lens: [f32; 3],
    environment_sampling: bool,
    full_shader: bool,
    geometry: u64,
    revision: u64,
}

struct Geometry {
    key: u64,
    nodes: wgpu::Buffer,
    tris: wgpu::Buffer,
    tri_info: wgpu::Buffer,
    verts: wgpu::Buffer,
    /// Material slots (texture array layers).
    layers: u32,
    floor: [f32; 4],
    eps: f32,
    center: glam::Vec3,
    diag: f32,
}

struct Packed {
    size: u32,
    layers: u32,
    textures: [wgpu::Texture; 3],
    views: [wgpu::TextureView; 3],
    /// Extended channels (coat, sheen, anisotropy, scattering, transmission, opacity, specular
    /// level): three rgba32uint arrays of half-float pairs, 1 x 1 when no set uses any.
    ext_size: u32,
    ext_textures: [wgpu::Texture; 3],
    ext_views: [wgpu::TextureView; 3],
}

/// Channels that make a slot need the full-size extended arrays.
fn uses_extended(m: &GpuMaterial) -> bool {
    m.extended.layer_of.iter().any(|&l| l >= 0) || m.channels.contains_key(&ChannelKind::Opacity) || m.channels.contains_key(&ChannelKind::Specular)
}

/// Rays must look through the surface for shadows (transmission, translucency, cut-out opacity).
fn see_through(m: &GpuMaterial) -> bool {
    [ChannelKind::Transmissive, ChannelKind::Translucency, ChannelKind::Opacity].iter().any(|k| m.channels.contains_key(k))
}

/// Largest extended-channel array side.
const MAX_EXT_TEXTURE: u32 = 1024;
const EXT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Uint;
/// Mean free path of subsurface scattering for a Scattering Color of 1, as a fraction of the
/// model's bounding-box diagonal (skin-like translucency on a head-sized model).
pub const SSS_RADIUS: f32 = 0.02;

/// Per-resolution buffers.
struct Frame {
    size: [u32; 2],
    accum: wgpu::Buffer,
    albedo: wgpu::Buffer,
    normal: wgpu::Buffer,
    ping: wgpu::Buffer,
    pong: wgpu::Buffer,
}

impl Frame {
    fn new(device: &wgpu::Device, size: [u32; 2]) -> Self {
        let bytes = (size[0] as u64 * size[1] as u64 * 16).max(16);
        let make = |label| device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        Self { size, accum: make("pt accum"), albedo: make("pt albedo"), normal: make("pt normal"), ping: make("pt ping"), pong: make("pt pong") }
    }
}

fn storage_entry(binding: u32, read_only: bool, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn uniform_entry(binding: u32, dynamic: bool, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None },
        count: None,
    }
}

fn texture_entry(binding: u32, dimension: wgpu::TextureViewDimension) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: dimension, multisampled: false },
        count: None,
    }
}

fn uint_texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Uint, view_dimension: wgpu::TextureViewDimension::D2Array, multisampled: false },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None }
}

fn compute_pipeline(device: &wgpu::Device, label: &str, module: &wgpu::ShaderModule, entry: &str, layouts: &[&wgpu::BindGroupLayout]) -> wgpu::ComputePipeline {
    let layouts: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().map(|l| Some(*l)).collect();
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &layouts, immediate_size: 0 });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&pl),
        module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// The edge-aware à-trous filter (separate so it can be tested on its own).
pub struct Denoiser {
    prepare: wgpu::ComputePipeline,
    atrous: wgpu::ComputePipeline,
    finish: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
    params: wgpu::Buffer,
    stride: u64,
}

/// À-trous iterations (strides 1, 2, 4, 8, 16).
const ATROUS_PASSES: u32 = 5;

impl Denoiser {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pt denoise"),
            source: wgpu::ShaderSource::Wgsl(include_str!("denoise.wgsl").into()),
        });
        let c = wgpu::ShaderStages::COMPUTE;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pt denoise"),
            entries: &[storage_entry(0, true, c), storage_entry(1, true, c), storage_entry(2, true, c), storage_entry(3, true, c), storage_entry(4, false, c), uniform_entry(5, true, c)],
        });
        let stride = (device.limits().min_uniform_buffer_offset_alignment as u64).max(16);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pt denoise params"),
            size: stride * (ATROUS_PASSES as u64 + 2),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            prepare: compute_pipeline(device, "pt denoise prepare", &module, "prepare", &[&layout]),
            atrous: compute_pipeline(device, "pt denoise atrous", &module, "atrous", &[&layout]),
            finish: compute_pipeline(device, "pt denoise finish", &module, "finish", &[&layout]),
            layout,
            params,
            stride,
        }
    }

    /// Denoise the mean of `samples` accumulated samples into `frame.ping`.
    fn encode(&self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder, frame: &Frame, samples: u32) {
        let [w, h] = frame.size;
        let group = |src: &wgpu::Buffer, dst: &wgpu::Buffer| device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pt denoise"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: frame.accum.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: frame.albedo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: frame.normal.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: src.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: dst.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.params, offset: 0, size: wgpu::BufferSize::new(16) }),
                },
            ],
        });
        let to_ping = group(&frame.pong, &frame.ping);
        let to_pong = group(&frame.ping, &frame.pong);
        for k in 0..ATROUS_PASSES + 2 {
            let stride = if (1..=ATROUS_PASSES).contains(&k) { 1u32 << (k - 1) } else { 1 };
            queue.write_buffer(&self.params, k as u64 * self.stride, bytemuck::cast_slice(&[w, h, stride, samples]));
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("pt denoise"), timestamp_writes: None });
        let groups = [w.div_ceil(8), h.div_ceil(8)];
        let offset = |k: u32| (k as u64 * self.stride) as u32;
        // prepare: -> ping; à-trous ping -> pong -> ping ...; finish: last -> other.
        pass.set_pipeline(&self.prepare);
        pass.set_bind_group(0, &to_ping, &[offset(0)]);
        pass.dispatch_workgroups(groups[0], groups[1], 1);
        pass.set_pipeline(&self.atrous);
        for k in 1..=ATROUS_PASSES {
            pass.set_bind_group(0, if k % 2 == 1 { &to_pong } else { &to_ping }, &[offset(k)]);
            pass.dispatch_workgroups(groups[0], groups[1], 1);
        }
        // An odd number of passes leaves the result in pong; finish writes ping.
        debug_assert!(ATROUS_PASSES % 2 == 1);
        pass.set_pipeline(&self.finish);
        pass.set_bind_group(0, &to_ping, &[offset(ATROUS_PASSES + 1)]);
        pass.dispatch_workgroups(groups[0], groups[1], 1);
    }

    /// Denoise an image given as the per-pixel sum of `samples` samples (`accum`, w = sum of
    /// squared luminance), albedo (w = depth) and normal (w = 0 for background) guides.
    pub fn denoise_image(&self, device: &wgpu::Device, queue: &wgpu::Queue, size: [u32; 2], samples: u32, accum: &[[f32; 4]], albedo: &[[f32; 4]], normal: &[[f32; 4]]) -> Vec<[f32; 4]> {
        let frame = Frame::new(device, size);
        queue.write_buffer(&frame.accum, 0, bytemuck::cast_slice(accum));
        queue.write_buffer(&frame.albedo, 0, bytemuck::cast_slice(albedo));
        queue.write_buffer(&frame.normal, 0, bytemuck::cast_slice(normal));
        let mut encoder = device.create_command_encoder(&Default::default());
        self.encode(device, queue, &mut encoder, &frame, samples);
        queue.submit([encoder.finish()]);
        read_vec4(device, queue, &frame.ping, size)
    }
}

fn read_vec4(device: &wgpu::Device, queue: &wgpu::Queue, buffer: &wgpu::Buffer, size: [u32; 2]) -> Vec<[f32; 4]> {
    let bytes = size[0] as u64 * size[1] as u64 * 16;
    let read = device.create_buffer(&wgpu::BufferDescriptor { label: Some("pt readback"), size: bytes, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &read, 0, bytes);
    queue.submit([encoder.finish()]);
    let slice = read.slice(..);
    slice.map_async(wgpu::MapMode::Read, |r| if let Err(e) = r { log::warn!("path tracer readback failed: {e}") });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    // A lost device must not take the app down: show an empty frame and log why.
    let out = match slice.get_mapped_range() {
        Ok(mapped) => bytemuck::cast_slice::<u8, [f32; 4]>(&mapped).to_vec(),
        Err(e) => {
            log::warn!("path tracer readback unavailable: {e}");
            return vec![[0.0; 4]; size[0] as usize * size[1] as usize];
        }
    };
    read.unmap();
    out
}

/// Deepest root-to-leaf path (nodes) of a flattened tree.
fn tree_depth(nodes: &[[u32; 8]]) -> usize {
    let mut deepest = 0;
    let mut todo = vec![(0usize, 1usize)];
    while let Some((i, d)) = todo.pop() {
        if i >= nodes.len() {
            continue;
        }
        deepest = deepest.max(d);
        if nodes[i][7] == 0 {
            let l = nodes[i][3] as usize;
            todo.push((l, d + 1));
            todo.push((l + 1, d + 1));
        }
    }
    deepest
}

/// Which compiled variant of the trace shader a frame needs (pipeline constants of
/// pathtrace.wgsl). Code a scene cannot reach is compiled out: the full shader needs about twice
/// the registers of the lean one and spilled on integrated AMD GPUs, where the Render mode went
/// from ~14 to ~1 sample per second after the extended channels arrived (0.6.0).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct TraceVariant {
    /// Some material has an extended channel (coat, sheen, anisotropy, translucency, transmission,
    /// subsurface, opacity, specular level).
    pub extended: bool,
    /// HDRI importance sampling (an HDRI with environment sampling on).
    pub env_sampling: bool,
}

impl TraceVariant {
    pub(crate) fn for_scene(materials: &std::collections::HashMap<u32, GpuMaterial>, env_sampling: bool, full: bool) -> Self {
        Self { extended: full || materials.values().any(uses_extended), env_sampling: full || env_sampling }
    }

    /// Override constants for the pipeline.
    pub(crate) fn constants(self) -> [(&'static str, f64); 2] {
        [("EXTENDED", self.extended as u32 as f64), ("ENV_SAMPLING", self.env_sampling as u32 as f64)]
    }
}

pub(crate) struct PathTracer {
    trace_module: wgpu::ShaderModule,
    trace_pipeline_layout: wgpu::PipelineLayout,
    /// Trace pipelines compiled so far, per variant (built on first use).
    traces: std::collections::BTreeMap<TraceVariant, wgpu::ComputePipeline>,
    variant: TraceVariant,
    trace_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    pack: wgpu::ComputePipeline,
    pack_layout: wgpu::BindGroupLayout,
    pack_ext: wgpu::ComputePipeline,
    pack_ext_layout: wgpu::BindGroupLayout,
    display: wgpu::RenderPipeline,
    display_layout: wgpu::BindGroupLayout,
    denoiser: Denoiser,
    params: wgpu::Buffer,
    param_stride: u64,
    display_params: wgpu::Buffer,
    sampler: wgpu::Sampler,
    pack_sampler: wgpu::Sampler,
    geometry: Option<Geometry>,
    packed: Option<Packed>,
    /// Material slots to re-pack; `all_dirty` re-packs every slot.
    dirty: BTreeSet<u32>,
    all_dirty: bool,
    /// Bumped when packed textures or the environment change.
    revision: u64,
    frame: Option<Frame>,
    signature: Option<Signature>,
    samples: u32,
    seed: u32,
    passes_per_frame: u32,
    samples_per_second: f32,
    /// Tracing time since the last restart (seconds).
    elapsed: f32,
    /// Exposure, tone map and denoise of the image last written to the target.
    shown: Option<([f32; 3], bool, u32)>,
}

impl PathTracer {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let c = wgpu::ShaderStages::COMPUTE;
        let trace_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("path trace"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pathtrace.wgsl").into()),
        });
        let trace_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace"),
            entries: &[
                storage_entry(0, true, c),
                storage_entry(1, true, c),
                storage_entry(2, true, c),
                storage_entry(3, true, c),
                storage_entry(4, false, c),
                storage_entry(5, false, c),
                storage_entry(6, false, c),
                uniform_entry(7, true, c),
                storage_entry(8, true, c),
            ],
        });
        let d2a = wgpu::TextureViewDimension::D2Array;
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("path trace textures"),
            entries: &[
                sampler_entry(0),
                texture_entry(1, d2a),
                texture_entry(2, d2a),
                texture_entry(3, d2a),
                texture_entry(4, wgpu::TextureViewDimension::D2),
                sampler_entry(5),
                uint_texture_entry(6),
                uint_texture_entry(7),
                uint_texture_entry(8),
            ],
        });
        let trace_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("path trace"), bind_group_layouts: &[Some(&trace_layout), Some(&texture_layout)], immediate_size: 0 });

        let pack_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pt pack"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pathtrace_pack.wgsl").into()),
        });
        let mut pack_entries = vec![sampler_entry(0)];
        pack_entries.extend((1..=6).map(|b| texture_entry(b, wgpu::TextureViewDimension::D2)));
        pack_entries.extend((7..=9).map(|b| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: c,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: ARRAY_FORMAT, view_dimension: wgpu::TextureViewDimension::D2 },
            count: None,
        }));
        let pack_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("pt pack"), entries: &pack_entries });
        let pack = compute_pipeline(device, "pt pack", &pack_module, "main", &[&pack_layout]);
        let pack_ext_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pt pack extended"),
            source: wgpu::ShaderSource::Wgsl(include_str!("pathtrace_pack_ext.wgsl").into()),
        });
        let mut ext_entries = vec![sampler_entry(0), texture_entry(1, wgpu::TextureViewDimension::D2Array), texture_entry(2, wgpu::TextureViewDimension::D2), texture_entry(3, wgpu::TextureViewDimension::D2), uniform_entry(4, false, c)];
        ext_entries.extend((5..=7).map(|b| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: c,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: EXT_FORMAT, view_dimension: wgpu::TextureViewDimension::D2 },
            count: None,
        }));
        let pack_ext_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("pt pack extended"), entries: &ext_entries });
        let pack_ext = compute_pipeline(device, "pt pack extended", &pack_ext_module, "main", &[&pack_ext_layout]);

        let display_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pt display"),
            source: wgpu::ShaderSource::Wgsl(concat!(include_str!("tonemap.wgsl"), include_str!("pathtrace_display.wgsl")).into()),
        });
        let f = wgpu::ShaderStages::FRAGMENT;
        let display_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pt display"),
            entries: &[storage_entry(0, true, f), storage_entry(1, true, f), uniform_entry(2, false, f)],
        });
        let display_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("pt display"), bind_group_layouts: &[Some(&display_layout)], immediate_size: 0 });
        let display = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pt display"),
            layout: Some(&display_pl),
            vertex: wgpu::VertexState { module: &display_module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &display_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: crate::OUTPUT_FORMAT, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let param_stride = uniform_stride(std::mem::size_of::<TraceParams>() as u64, device.limits().min_uniform_buffer_offset_alignment as u64);
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pt params"),
            size: param_stride * MAX_PASSES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let display_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("pt display params"),
            size: std::mem::size_of::<DisplayParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pt material"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let pack_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("pt pack"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            trace_module,
            trace_pipeline_layout,
            traces: std::collections::BTreeMap::new(),
            variant: TraceVariant { extended: true, env_sampling: true },
            trace_layout,
            texture_layout,
            pack,
            pack_layout,
            pack_ext,
            pack_ext_layout,
            display,
            display_layout,
            denoiser: Denoiser::new(device),
            params,
            param_stride,
            display_params,
            sampler,
            pack_sampler,
            geometry: None,
            packed: None,
            dirty: BTreeSet::new(),
            all_dirty: true,
            revision: 0,
            frame: None,
            signature: None,
            samples: 0,
            seed: 0,
            passes_per_frame: 1,
            samples_per_second: 0.0,
            elapsed: 0.0,
            shown: None,
        }
    }

    pub(crate) fn mark_slot(&mut self, slot: u32) {
        self.dirty.insert(slot);
    }

    pub(crate) fn mark_all(&mut self) {
        self.all_dirty = true;
    }

    pub(crate) fn environment_changed(&mut self) {
        self.revision += 1;
    }

    /// Mean of the accumulated samples, linear RGB (tests and diagnostics).
    pub(crate) fn read_mean(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<[f32; 4]>> {
        let frame = self.frame.as_ref()?;
        let n = self.samples.max(1) as f32;
        Some(read_vec4(device, queue, &frame.accum, frame.size).into_iter().map(|c| [c[0] / n, c[1] / n, c[2] / n, c[3] / n]).collect())
    }

    pub(crate) fn read_denoised(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Option<Vec<[f32; 4]>> {
        let frame = self.frame.as_ref()?;
        Some(read_vec4(device, queue, &frame.ping, frame.size))
    }

    fn upload_geometry(&mut self, device: &wgpu::Device, scene: &PathTraceScene) -> Result<(), String> {
        let flat = scene.bvh.flatten();
        if tree_depth(&flat.nodes) + 2 >= STACK_DEPTH {
            return Err("This model's BVH is too deep for GPU path tracing".into());
        }
        let mesh = scene.mesh;
        let layers = mesh.materials.len().max(mesh.tri_material.iter().map(|&m| m as usize + 1).max().unwrap_or(1)).max(1) as u32;
        let max_layers = device.limits().max_texture_array_layers;
        let tri_info: Vec<[u32; 4]> = flat
            .tri_ids
            .iter()
            .map(|&t| {
                let t = t as usize;
                let i = &mesh.indices[t * 3..t * 3 + 3];
                [i[0], i[1], i[2], mesh.tri_material.get(t).copied().unwrap_or(0).min(max_layers - 1)]
            })
            .collect();
        let verts: Vec<[f32; 12]> = (0..mesh.vertex_count())
            .map(|i| {
                let n = mesh.normals[i];
                let t = mesh.tangents.get(i).copied().unwrap_or(glam::Vec4::ZERO);
                let uv = mesh.uvs[i];
                [n.x, n.y, n.z, uv.x, t.x, t.y, t.z, t.w, uv.y, 0.0, 0.0, 0.0]
            })
            .collect();
        let limits = device.limits();
        let max = (limits.max_storage_buffer_binding_size as u64).min(limits.max_buffer_size);
        for (what, bytes) in [("BVH nodes", flat.nodes.len() * 32), ("triangles", flat.tris.len() * 48), ("vertices", verts.len() * 48)] {
            if bytes as u64 > max {
                return Err(format!("Path tracing: the model's {what} need {} MB of GPU buffer, this GPU allows {} MB", bytes >> 20, max >> 20));
            }
        }
        let buffer = |label: &str, data: &[u8]| {
            use wgpu::util::DeviceExt;
            let mut padded = data.to_vec();
            padded.resize(data.len().max(16), 0);
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: &padded, usage: wgpu::BufferUsages::STORAGE })
        };
        let b = mesh.bounds;
        let center = (b.min + b.max) * 0.5;
        let diag = (b.max - b.min).length().max(1e-6);
        self.geometry = Some(Geometry {
            key: scene.key,
            nodes: buffer("pt nodes", bytemuck::cast_slice(&flat.nodes)),
            tris: buffer("pt tris", bytemuck::cast_slice(&flat.tris)),
            tri_info: buffer("pt tri info", bytemuck::cast_slice(&tri_info)),
            verts: buffer("pt verts", bytemuck::cast_slice(&verts)),
            layers: layers.min(max_layers),
            floor: [center.x, b.min.y - diag * 1e-4, center.z, diag * 1.5],
            eps: diag * 2e-5,
            center,
            diag,
        });
        Ok(())
    }

    /// Packed texture sizes (base arrays, extended arrays): the largest material channel
    /// (capped), shrunk to the memory budget. The extended arrays are 1 x 1 when no set has any
    /// extended channel.
    fn texture_size(device: &wgpu::Device, materials: &std::collections::HashMap<u32, GpuMaterial>, layers: u32) -> (u32, u32) {
        let largest = materials.values().flat_map(|m| PACKED.iter().filter_map(|k| m.channels.get(k).map(|t| t.size))).max().unwrap_or(16);
        let mut size = largest.clamp(16, MAX_TEXTURE.min(device.limits().max_texture_dimension_2d)).next_power_of_two().min(MAX_TEXTURE);
        let extended = materials.values().any(uses_extended);
        let ext = |size: u32| if extended { size.min(MAX_EXT_TEXTURE) } else { 1 };
        while size > 256 && (3 * 8 * (size as u64).pow(2) + 3 * 16 * (ext(size) as u64).pow(2)) * layers as u64 > TEXTURE_BUDGET {
            size /= 2;
        }
        (size, ext(size))
    }

    fn pack(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, materials: &std::collections::HashMap<u32, GpuMaterial>, defaults: &std::collections::HashMap<ChannelKind, ChannelTexture>, ext_empty: &wgpu::TextureView) -> bool {
        let layers = self.geometry.as_ref().map_or(1, |g| g.layers);
        let (size, ext_size) = Self::texture_size(device, materials, layers);
        if self.packed.as_ref().is_none_or(|p| p.size != size || p.layers != layers || p.ext_size != ext_size) {
            let make = |label| device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ARRAY_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            let textures = [make("pt base+rough"), make("pt normal+metal"), make("pt emissive+height")];
            let views = [0, 1, 2].map(|i| textures[i].create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() }));
            let make_ext = |label| device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: ext_size, height: ext_size, depth_or_array_layers: layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: EXT_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            let ext_textures = [make_ext("pt extended 0"), make_ext("pt extended 1"), make_ext("pt extended 2")];
            let ext_views = [0, 1, 2].map(|i| ext_textures[i].create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() }));
            self.packed = Some(Packed { size, layers, textures, views, ext_size, ext_textures, ext_views });
            self.all_dirty = true;
        }
        let slots: Vec<u32> = if self.all_dirty { (0..layers).collect() } else { self.dirty.iter().copied().filter(|&s| s < layers).collect() };
        self.all_dirty = false;
        self.dirty.clear();
        if slots.is_empty() {
            return false;
        }
        let packed = self.packed.as_ref().expect("created above");
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("pt pack") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("pt pack"), timestamp_writes: None });
            pass.set_pipeline(&self.pack);
            for slot in slots {
                let material = materials.get(&slot);
                let mut entries = vec![wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(&self.pack_sampler) }];
                for (i, k) in PACKED.iter().enumerate() {
                    let view = material.and_then(|m| m.channels.get(k)).map_or(&defaults[k].view, |t| &t.view);
                    entries.push(wgpu::BindGroupEntry { binding: i as u32 + 1, resource: wgpu::BindingResource::TextureView(view) });
                }
                let layer_views: Vec<wgpu::TextureView> = packed
                    .textures
                    .iter()
                    .map(|t| t.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: slot,
                        array_layer_count: Some(1),
                        ..Default::default()
                    }))
                    .collect();
                for (i, v) in layer_views.iter().enumerate() {
                    entries.push(wgpu::BindGroupEntry { binding: 7 + i as u32, resource: wgpu::BindingResource::TextureView(v) });
                }
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("pt pack"), layout: &self.pack_layout, entries: &entries });
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(packed.size.div_ceil(8), packed.size.div_ceil(8), 1);

                // Extended channels from the viewport's packed array (packed before this call).
                use wgpu::util::DeviceExt;
                let layer_of = material.map_or([-1; 7], |m| m.extended.layer_of);
                let ext_view = material.and_then(|m| m.extended.texture.as_ref()).map_or(ext_empty, |t| &t.1);
                let layer_of = if material.and_then(|m| m.extended.texture.as_ref()).is_some() { layer_of } else { [-1; 7] };
                let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("pt pack extended"),
                    contents: bytemuck::cast_slice(&[layer_of[0], layer_of[1], layer_of[2], layer_of[3], layer_of[4], layer_of[5], layer_of[6], -1]),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
                let channel = |k: ChannelKind| material.and_then(|m| m.channels.get(&k)).map_or(&defaults[&k].view, |t| &t.view);
                let ext_layers: Vec<wgpu::TextureView> = packed
                    .ext_textures
                    .iter()
                    .map(|t| t.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: slot,
                        array_layer_count: Some(1),
                        ..Default::default()
                    }))
                    .collect();
                let ext_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("pt pack extended"),
                    layout: &self.pack_ext_layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(&self.pack_sampler) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(ext_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(channel(ChannelKind::Opacity)) },
                        wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(channel(ChannelKind::Specular)) },
                        wgpu::BindGroupEntry { binding: 4, resource: uniform.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&ext_layers[0]) },
                        wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&ext_layers[1]) },
                        wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&ext_layers[2]) },
                    ],
                });
                pass.set_pipeline(&self.pack_ext);
                pass.set_bind_group(0, &ext_group, &[]);
                pass.dispatch_workgroups(packed.ext_size.div_ceil(8), packed.ext_size.div_ceil(8), 1);
                pass.set_pipeline(&self.pack);
            }
        }
        queue.submit([encoder.finish()]);
        true
    }

    /// Trace, denoise and display one frame into `target` (single-sample, `size`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &RenderTarget,
        params: &ViewParams,
        scene: &PathTraceScene,
        settings: &PathTraceSettings,
        materials: &std::collections::HashMap<u32, GpuMaterial>,
        defaults: &std::collections::HashMap<ChannelKind, ChannelTexture>,
        environment: (&wgpu::TextureView, &wgpu::Sampler, bool),
        ext_empty: &wgpu::TextureView,
        env_cdf: &wgpu::Buffer,
    ) -> Result<PathTraceStatus, String> {
        let size = target.size;
        if self.geometry.as_ref().is_none_or(|g| g.key != scene.key) {
            self.geometry = None;
            self.upload_geometry(device, scene)?;
            self.all_dirty = true;
        }
        if self.pack(device, queue, materials, defaults, ext_empty) {
            self.revision += 1;
        }
        if self.frame.as_ref().is_none_or(|f| f.size != size) {
            self.frame = Some(Frame::new(device, size));
        }
        let geometry = self.geometry.as_ref().expect("uploaded above");
        let e = params.environment;
        let (env_view, env_sampler, hdri) = environment;
        let signature = Signature {
            view: params.view,
            proj: params.proj,
            light: [params.light_dir.x, params.light_dir.y, params.light_dir.z, params.light_intensity, params.light_color[0], params.light_color[1], params.light_color[2], 0.0],
            environment: e,
            environment_intensity: params.environment_intensity,
            height_scale: params.height_scale,
            background: params.background,
            size,
            bounces: settings.max_bounces,
            ground: settings.ground,
            ground_settings: settings.ground_settings,
            firefly_filter: settings.firefly_filter,
            clear_color: settings.clear_color,
            lens: [settings.depth_of_field, settings.focus, 0.0],
            environment_sampling: settings.environment_sampling,
            full_shader: settings.full_shader,
            geometry: geometry.key,
            revision: self.revision,
        };
        if self.signature != Some(signature) {
            self.signature = Some(signature);
            self.samples = 0;
            self.elapsed = 0.0;
        }
        let remaining = if render_done(settings, self.samples, self.elapsed) {
            0
        } else if settings.max_samples == 0 {
            u32::MAX
        } else {
            settings.max_samples.saturating_sub(self.samples)
        };
        let passes = if settings.paused { 0 } else { self.passes_per_frame.min(remaining).min(MAX_PASSES) };
        // Never show an empty accumulation, even when paused right at a restart.
        let passes = if self.samples == 0 { passes.max(1) } else { passes };
        let denoise = settings.denoise && self.samples + passes > 0;
        let look = [params.exposure, crate::grade::tone_map_id(params.post.tone_map), params.post.mapping_factor];
        if passes == 0 && self.shown == Some((look, denoise, self.samples)) {
            return Ok(self.status(settings, 0));
        }

        let frame = self.frame.as_ref().expect("created above");
        let inv_view_proj = (params.proj * params.view).inverse();
        let rotated = |d: glam::Vec3| d.normalize_or(glam::Vec3::Y);
        let v4 = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        let g = settings.ground_settings;
        let base = geometry.floor;
        let floor = [base[0] + g.offset[0], base[1] + g.offset[1], base[2] + g.offset[2], base[3]];
        let start = self.samples;
        // Thin lens around the camera (perspective views only).
        let orthographic = params.proj.w_axis.w == 1.0;
        let lens_radius = if orthographic { 0.0 } else { settings.depth_of_field.clamp(0.0, 1.0) * 0.12 * geometry.diag };
        let focus_distance = if settings.focus.is_finite() && settings.focus > 0.0 { settings.focus } else { (params.eye - geometry.center).length() }.max(1e-4);
        let camera = params.view.inverse();
        for k in 0..passes {
            self.seed = self.seed.wrapping_add(1);
            let p = TraceParams {
                inv_view_proj: inv_view_proj.to_cols_array_2d(),
                eye: params.eye.extend(0.0).to_array(),
                light_dir: rotated(params.light_dir).extend(params.light_intensity).to_array(),
                light_color: v4(params.light_color, params.environment_intensity),
                background: v4(params.background, params.height_scale),
                ground: v4(e.ground, 0.0),
                horizon: v4(e.horizon, 0.0),
                zenith: v4(e.zenith, 0.0),
                lights: [e.panels, e.top, e.key_softbox, if hdri { 1.0 } else { 0.0 }],
                env: [e.rotation, e.hdri_intensity, geometry.eps, if settings.firefly_filter { FIREFLY_CLAMP } else { f32::MAX }],
                floor: if settings.ground { floor } else { [0.0; 4] },
                size: [size[0], size[1], start + k, settings.max_bounces.min(16)],
                misc: [self.seed, (start + k == 0) as u32, materials.values().any(see_through) as u32, 0],
                ground_look: v4(g.reflectivity.map(|c| c.clamp(0.0, 1.0)), g.glossiness.clamp(0.0, 1.0)),
                ground_misc: [g.shadow_intensity.clamp(0.0, 1.0), g.visible_from_below as u32 as f32, settings.clear_color.is_some() as u32 as f32, base[3] / 1.5 * SSS_RADIUS],
                clear: v4(settings.clear_color.unwrap_or([0.0; 3]), 0.0),
                view_env: [e.background_opacity.clamp(0.0, 1.0), e.background_blur.clamp(0.0, 1.0), 0.0, (settings.environment_sampling && hdri) as u32 as f32],
                lens: [lens_radius, focus_distance, 0.0, 0.0],
                cam_right: camera.x_axis.truncate().normalize_or(glam::Vec3::X).extend(0.0).to_array(),
                cam_up: camera.y_axis.truncate().normalize_or(glam::Vec3::Y).extend(0.0).to_array(),
            };
            queue.write_buffer(&self.params, k as u64 * self.param_stride, bytemuck::bytes_of(&p));
        }
        let trace_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path trace"),
            layout: &self.trace_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: geometry.nodes.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: geometry.tris.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: geometry.tri_info.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: geometry.verts.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: frame.accum.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: frame.albedo.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 6, resource: frame.normal.as_entire_binding() },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.params,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<TraceParams>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 8, resource: env_cdf.as_entire_binding() },
            ],
        });
        let packed = self.packed.as_ref().expect("packed above");
        let texture_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("path trace textures"),
            layout: &self.texture_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&packed.views[0]) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&packed.views[1]) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&packed.views[2]) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(env_view) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(env_sampler) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&packed.ext_views[0]) },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&packed.ext_views[1]) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&packed.ext_views[2]) },
            ],
        });
        let variant = TraceVariant::for_scene(materials, settings.environment_sampling && hdri, settings.full_shader);
        self.variant = variant;
        if passes > 0 && !self.traces.contains_key(&variant) {
            let constants = variant.constants();
            let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("path trace"),
                layout: Some(&self.trace_pipeline_layout),
                module: &self.trace_module,
                entry_point: Some("main"),
                compilation_options: wgpu::PipelineCompilationOptions { constants: &constants, ..Default::default() },
                cache: None,
            });
            self.traces.insert(variant, pipeline);
        }
        let started = Instant::now();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("path trace") });
        if passes > 0 {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("path trace"), timestamp_writes: None });
            pass.set_pipeline(&self.traces[&variant]);
            pass.set_bind_group(1, &texture_group, &[]);
            for k in 0..passes {
                pass.set_bind_group(0, &trace_group, &[(k as u64 * self.param_stride) as u32]);
                pass.dispatch_workgroups(size[0].div_ceil(8), size[1].div_ceil(8), 1);
            }
        }
        let samples = self.samples + passes;
        if denoise {
            self.denoiser.encode(device, queue, &mut encoder, frame, samples);
        }
        queue.write_buffer(&self.display_params, 0, bytemuck::bytes_of(&DisplayParams { size: [size[0], size[1], samples, denoise as u32], look: [look[0], look[1], look[2], 0.0] }));
        let display_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pt display"),
            layout: &self.display_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: frame.accum.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: frame.ping.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: self.display_params.as_entire_binding() },
            ],
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pt display"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.output_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.display);
            pass.set_bind_group(0, &display_group, &[]);
            pass.draw(0..3, 0..1);
        }
        target.encode_display(&mut encoder);
        queue.submit([encoder.finish()]);
        // Wait so the next frame is sized from this one's real cost and the queue never backs up
        // (which is what would freeze the window).
        device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| format!("Path tracing: GPU wait failed: {e}"))?;
        let took = started.elapsed().as_secs_f32().max(1e-5);
        self.samples = samples;
        self.shown = Some((look, denoise, samples));
        if passes > 0 {
            self.elapsed += took;
            let per_pass = took / passes as f32;
            self.samples_per_second = passes as f32 / took;
            let fit = (settings.frame_budget_ms.max(1.0) * 1e-3 / per_pass).floor() as u32;
            self.passes_per_frame = fit.clamp(1, (self.passes_per_frame * 2).min(MAX_PASSES));
        }
        Ok(self.status(settings, passes))
    }

    fn status(&self, settings: &PathTraceSettings, passes: u32) -> PathTraceStatus {
        let size = self.frame.as_ref().map_or([0, 0], |f| f.size);
        PathTraceStatus {
            samples: self.samples,
            max_samples: settings.max_samples,
            samples_per_second: self.samples_per_second,
            passes,
            elapsed_s: self.elapsed,
            max_time_s: settings.max_time_s,
            size,
            done: render_done(settings, self.samples, self.elapsed),
            full_shader: self.variant.extended,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PathTraceSettings, TraceParams, fit_trace_size, render_done, tree_depth, uniform_stride};

    #[test]
    fn per_pass_parameters_sit_at_aligned_offsets() {
        assert_eq!(uniform_stride(256, 256), 256);
        assert_eq!(uniform_stride(304, 256), 512, "a block past the alignment takes the next multiple");
        assert_eq!(uniform_stride(48, 64), 64);
        assert_eq!(uniform_stride(100, 0), 100);
        let size = std::mem::size_of::<TraceParams>() as u64;
        for alignment in [32, 64, 128, 256] {
            let stride = uniform_stride(size, alignment);
            assert!(stride >= size && stride % alignment == 0, "{size} bytes at alignment {alignment}: {stride}");
        }
    }

    #[test]
    fn the_render_stops_at_the_sample_limit_or_at_the_time_limit_after_the_minimum_samples() {
        let s = PathTraceSettings { max_samples: 100, min_samples: 0, max_time_s: 0.0, ..Default::default() };
        assert!(!render_done(&s, 99, 1e6) && render_done(&s, 100, 0.0), "no time limit: samples only");
        let unlimited = PathTraceSettings { max_samples: 0, ..s };
        assert!(!render_done(&unlimited, u32::MAX - 1, 1e6), "0 samples and 0 seconds never stop");
        let timed = PathTraceSettings { max_samples: 0, max_time_s: 10.0, min_samples: 8, ..s };
        assert!(!render_done(&timed, 50, 9.9), "under the time limit");
        assert!(render_done(&timed, 50, 10.0), "time is up");
        assert!(!render_done(&timed, 7, 60.0), "time is up but the minimum samples are not done yet");
        assert!(render_done(&timed, 8, 60.0));
        let both = PathTraceSettings { max_samples: 20, ..timed };
        assert!(render_done(&both, 20, 0.1), "whichever limit comes first");
    }

    #[test]
    fn trace_size_fits_the_buffer_limit_keeping_the_aspect() {
        assert_eq!(fit_trace_size([1920, 1080], 256 << 20), [1920, 1080]);
        let [w, h] = fit_trace_size([8192, 5434], 256 << 20);
        assert!(w as u64 * h as u64 * 16 <= 256 << 20, "{w}x{h}");
        assert!(((w as f32 / h as f32) - 8192.0 / 5434.0).abs() < 0.01);
        assert_eq!(fit_trace_size([5, 5], 0), [1, 1]);
    }

    #[test]
    fn tree_depth_counts_the_longest_path_and_ignores_empty_trees() {
        assert_eq!(tree_depth(&[]), 0);
        // root -> (leaf, interior -> (leaf, leaf))
        let leaf = [0, 0, 0, 0, 0, 0, 0, 1];
        let nodes = [[0, 0, 0, 1, 0, 0, 0, 0], leaf, [0, 0, 0, 3, 0, 0, 0, 0], leaf, leaf];
        assert_eq!(tree_depth(&nodes), 3);
    }
}
