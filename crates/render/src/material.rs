//! Per-texture-set channel textures, updated tile by tile from composite `TiledImage`s.

use std::collections::BTreeMap;

use egui_wgpu::wgpu;
use half::f16;
use subcraft_core::ChannelKind;
use subcraft_image::dilate::DisplayPadding;
use subcraft_image::{TILE_SIZE, TILE_TEXELS, TiledImage};

/// Channels the viewport shader reads, in binding order (after the sampler).
pub const SHADED_CHANNELS: [ChannelKind; 7] = [
    ChannelKind::BaseColor,
    ChannelKind::Roughness,
    ChannelKind::Metallic,
    ChannelKind::Normal,
    ChannelKind::Emissive,
    ChannelKind::Height,
    ChannelKind::AmbientOcclusion,
];

pub struct ChannelTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub size: u32,
    pub comps: usize,
    pub(crate) mip_views: Vec<wgpu::TextureView>,
    pub(crate) mip_inputs: Vec<wgpu::BindGroup>,
}

pub(crate) fn format_for(comps: usize) -> wgpu::TextureFormat {
    match comps {
        1 => wgpu::TextureFormat::R16Float,
        2 => wgpu::TextureFormat::Rg16Float,
        _ => wgpu::TextureFormat::Rgba16Float,
    }
}

impl ChannelTexture {
    pub fn new(device: &wgpu::Device, size: u32, comps: usize, label: &str) -> Self {
        Self::create(device, size, comps, label, None)
    }

    pub(crate) fn new_mipmapped(device: &wgpu::Device, size: u32, comps: usize, label: &str, layout: &wgpu::BindGroupLayout) -> Self {
        Self::create(device, size, comps, label, Some(layout))
    }

    fn create(device: &wgpu::Device, size: u32, comps: usize, label: &str, layout: Option<&wgpu::BindGroupLayout>) -> Self {
        let levels = if layout.is_some() { size.ilog2() + 1 } else { 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: format_for(comps),
            // Render attachment: a full upload clears to the image's fill on the GPU.
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mip_views: Vec<_> = (0..levels).map(|level| texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level, mip_level_count: Some(1), ..Default::default()
        })).collect();
        let mip_inputs = layout.map(|layout| mip_views.iter().take((levels - 1) as usize).map(|view| device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("mip source"), layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) }],
        })).collect()).unwrap_or_default();
        Self { texture, view, size, comps, mip_views, mip_inputs }
    }

    /// Upload all of `image`: clear to its fill value on the GPU, then upload only the allocated
    /// tiles (an unallocated tile is the fill). A composite still warming up is mostly fill, so
    /// creating its texture costs a clear instead of hundreds of megabytes of uploads.
    pub fn upload_all(&self, device: &wgpu::Device, queue: &wgpu::Queue, image: &TiledImage) {
        let mut fill = image.fill();
        if image.comps() == 3 {
            fill[3] = 1.0;
        }
        // The f16 value a fill tile upload would store, exactly representable for the clear.
        let c = |i: usize| f16::from_f32(fill[i]).to_f64();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("channel clear") });
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("channel clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.mip_views[0],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: c(0), g: c(1), b: c(2), a: c(3) }), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        // Submitted before the tile writes below: queued writes run ahead of the next submission.
        queue.submit([encoder.finish()]);
        let allocated: Vec<usize> = (0..image.tile_count()).filter(|&t| image.is_allocated(t)).collect();
        self.upload(queue, image, &allocated);
    }

    /// [`ChannelTexture::upload_all`] through display padding: the fill tiles whose gutter shows
    /// an allocated neighbour's island texels are uploaded too.
    pub fn upload_all_padded(&self, device: &wgpu::Device, queue: &wgpu::Queue, image: &TiledImage, padding: Option<&DisplayPadding>) {
        let Some(padding) = padding else { return self.upload_all(device, queue, image) };
        let allocated: Vec<usize> = (0..image.tile_count()).filter(|&t| image.is_allocated(t)).collect();
        let tiles = padding.affected(&allocated);
        let unallocated: Vec<usize> = tiles.iter().copied().filter(|&t| !image.is_allocated(t)).collect();
        // Clear + allocated tiles as before, then the fill tiles that border islands.
        self.upload_all(device, queue, image);
        self.upload_padded(queue, image, &unallocated, Some(padding));
        // The allocated tiles again, now padded (upload_all wrote them without padding).
        let padded: Vec<usize> = allocated.into_iter().filter(|&t| !padding.tile(t).is_empty()).collect();
        self.upload_padded(queue, image, &padded, Some(padding));
    }

    /// 1×1 texture holding a constant (channel default when a texture set lacks the channel).
    pub fn constant(device: &wgpu::Device, queue: &wgpu::Queue, value: [f32; 4], comps: usize, label: &str) -> Self {
        let t = Self::new(device, 1, comps, label);
        let data: Vec<f16> = value[..comps].iter().map(|&v| f16::from_f32(v)).collect();
        queue.write_texture(
            t.texture.as_image_copy(),
            bytemuck::cast_slice(&data),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(comps as u32 * 2), rows_per_image: None },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        t
    }

    /// Upload tiles of `image` (same size; 3-component images are padded to RGBA).
    pub fn upload(&self, queue: &wgpu::Queue, image: &TiledImage, tiles: &[usize]) {
        self.upload_padded(queue, image, tiles, None);
    }

    /// [`ChannelTexture::upload`] with the gutter texels of `padding` (when given) showing their
    /// island texel instead of their own value.
    pub fn upload_padded(&self, queue: &wgpu::Queue, image: &TiledImage, tiles: &[usize], padding: Option<&DisplayPadding>) {
        let src_comps = image.comps();
        // GPU texel layout: there is no 3-component float format, RGB is stored as RGBA.
        let comps = if src_comps == 3 { 4 } else { src_comps };
        let mut fill_tile: Option<Vec<f16>> = None;
        let mut padded: Vec<f16> = Vec::new();
        let mut padded_tile: Vec<f16>;
        for &t in tiles {
            let r = image.tile_rect(t);
            let data: &[f16] = match image.tile(t) {
                Some(tile) if src_comps == 3 => {
                    padded.clear();
                    for px in tile.data.chunks_exact(3) {
                        padded.extend_from_slice(&[px[0], px[1], px[2], f16::ONE]);
                    }
                    &padded
                }
                Some(tile) => &tile.data,
                None => fill_tile.get_or_insert_with(|| {
                    let mut f = image.fill();
                    if src_comps == 3 {
                        f[3] = 1.0;
                    }
                    (0..TILE_TEXELS * comps).map(|i| f16::from_f32(f[i % comps])).collect()
                }),
            };
            let pads = padding.map_or(&[][..], |p| p.tile(t));
            let data: &[f16] = if pads.is_empty() {
                data
            } else {
                let mut out = data.to_vec();
                let fill = image.fill().map(f16::from_f32);
                for p in pads {
                    let d = p.dst as usize * comps;
                    match image.tile(p.src_tile as usize) {
                        Some(src) => {
                            let s = p.src as usize * src_comps;
                            out[d..d + src_comps].copy_from_slice(&src.data[s..s + src_comps]);
                        }
                        None => out[d..d + src_comps].copy_from_slice(&fill[..src_comps]),
                    }
                }
                padded_tile = out;
                &padded_tile
            };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: r.x0 as u32, y: r.y0 as u32, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice(data),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(TILE_SIZE * comps as u32 * 2),
                    rows_per_image: Some(TILE_SIZE),
                },
                wgpu::Extent3d { width: r.width() as u32, height: r.height() as u32, depth_or_array_layers: 1 },
            );
        }
    }
}

/// Channel textures + bind group of one texture set (material slot).
pub struct GpuMaterial {
    pub albedo_filter: subcraft_image::TextureFilter,
    pub channels: BTreeMap<ChannelKind, ChannelTexture>,
    /// Baked mesh maps (2D view display).
    pub mesh_maps: BTreeMap<subcraft_core::MeshMapKind, ChannelTexture>,
    pub bind_group: Option<wgpu::BindGroup>,
    pub bake_bind_groups: BTreeMap<subcraft_core::MeshMapKind, wgpu::BindGroup>,
    /// How the viewport draws this set's opacity (issue #145).
    pub alpha: subcraft_doc::AlphaSettings,
    /// Its shader instance's parameters (Shader Settings).
    pub shader: subcraft_doc::ShaderParams,
    /// Its mixing settings (Texture Set Settings), see `Renderer::set_mixing`.
    pub mixing: subcraft_doc::MixingSettings,
    /// The texture set has an AO channel of its own (not the baked map standing in).
    pub has_ao_channel: bool,
    /// Drawn tinted: the texture set under the cursor or hovered in the Texture Set List.
    pub highlight: bool,
    /// `MaterialParams` uniform (binding 10), created with the bind group.
    pub(crate) params: Option<wgpu::Buffer>,
    /// A layer's evaluated mask, shown alone on the model while `ViewParams::mask_view` is set.
    pub mask_view: Option<ChannelTexture>,
    /// The part overlay laid over this set (binding 12); `None` draws the set as it is.
    pub overlay: Option<OverlayTexture>,
    /// Coat, sheen, anisotropy, subsurface, transmission and displacement packed for the
    /// shader (binding 13).
    pub(crate) extended: crate::extended::Extended,
}

/// A small UV-space mask the viewport shader lays over a texture set. R greys the surface out
/// with diagonal lines (geometry a geometry mask leaves out); G tints it (the part or the
/// Polygon Fill element under the cursor).
pub struct OverlayTexture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub size: u32,
}

impl OverlayTexture {
    /// `rg`: `size` x `size` texels of two bytes (grey-out, tint), rows from V = 0.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, size: u32, rg: &[u8]) -> Self {
        let size = size.max(1);
        assert_eq!(rg.len(), (size * size * 2) as usize, "two bytes per overlay texel");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("part overlay"),
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            texture.as_image_copy(),
            rg,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size * 2), rows_per_image: Some(size) },
            wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view, size }
    }
}

impl GpuMaterial {
    pub fn new() -> Self {
        Self {
            albedo_filter: Default::default(),
            channels: BTreeMap::new(),
            mesh_maps: BTreeMap::new(),
            bind_group: None,
            bake_bind_groups: BTreeMap::new(),
            alpha: Default::default(),
            shader: Default::default(),
            mixing: subcraft_doc::MixingSettings::LEGACY,
            has_ao_channel: false,
            highlight: false,
            params: None,
            mask_view: None,
            overlay: None,
            extended: crate::extended::Extended::new(),
        }
    }

    /// Whether this material is drawn in the blended pass (after the opaque ones, no depth write).
    pub fn blends(&self) -> bool {
        self.alpha.mode == subcraft_doc::AlphaMode::Blend && !self.alpha.dithering
    }
}

/// `MaterialParams` of `viewport.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MaterialParams {
    /// x: mode (0 opaque, 1 test, 2 blend), y: threshold, z: 1 = dithering.
    pub alpha: [f32; 4],
    /// Shader Settings: x AO intensity, y emissive intensity, z horizon fading; w: 1 = highlighted.
    pub shader: [f32; 4],
    /// Layers of the extended channel groups 0..4 and 4..7 in binding 13 (-1 = absent), and
    /// x anisotropy, y subsurface scattering, z translucency on (see `extended.rs`).
    pub ext_layers_a: [f32; 4],
    pub ext_layers_b: [f32; 4],
    pub ext_flags: [f32; 4],
    /// Mixing settings: x 1 = Normal mixing Replace (the Height channel is not folded into the
    /// normal), y 1 = Smooth (Sobel) height to normal, z 1 = AO channel times the baked AO map.
    pub mixing: [f32; 4],
}

impl MaterialParams {
    pub fn new(alpha: &subcraft_doc::AlphaSettings, shader: &subcraft_doc::ShaderParams, highlight: bool) -> Self {
        use subcraft_doc::AlphaMode;
        let mode = match alpha.mode {
            AlphaMode::Opaque => 0.0,
            AlphaMode::Test => 1.0,
            AlphaMode::Blend => 2.0,
        };
        let dither = if alpha.mode != AlphaMode::Opaque && alpha.dithering { 1.0 } else { 0.0 };
        let s = shader.clamped();
        Self {
            alpha: [mode, alpha.threshold.clamp(0.0, 1.0), dither, 0.0],
            shader: [s.ao_intensity, s.emissive_intensity, s.horizon_fading, if highlight { 1.0 } else { 0.0 }],
            ext_layers_a: [-1.0; 4],
            ext_layers_b: [-1.0, -1.0, -1.0, 0.0],
            ext_flags: [0.0; 4],
            mixing: [0.0; 4],
        }
    }

    /// With the texture set's mixing settings; the AO multiply needs an AO channel of its own.
    pub fn with_mixing(self, mixing: &subcraft_doc::MixingSettings, has_ao_channel: bool) -> Self {
        use subcraft_doc::{AoMixing, HeightToNormal, NormalMixing};
        let flag = |b: bool| if b { 1.0 } else { 0.0 };
        Self {
            mixing: [
                flag(mixing.normal == NormalMixing::Replace),
                flag(mixing.height_to_normal == HeightToNormal::Smooth),
                flag(has_ao_channel && mixing.ao == AoMixing::Multiply),
                0.0,
            ],
            ..self
        }
    }

    /// With the extended channel layers and flags of [`crate::extended::Extended::params`].
    pub fn with_extended(self, ext: [[f32; 4]; 3]) -> Self {
        Self { ext_layers_a: ext[0], ext_layers_b: ext[1], ext_flags: ext[2], ..self }
    }
}

/// A `MaterialParams` uniform buffer.
pub(crate) fn params_buffer(device: &wgpu::Device, params: &MaterialParams) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("material params"),
        contents: bytemuck::bytes_of(params),
        usage: wgpu::BufferUsages::UNIFORM,
    })
}

impl Default for GpuMaterial {
    fn default() -> Self {
        Self::new()
    }
}
