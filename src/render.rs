use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use winit::window::Window;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    scale: [f32; 2],
    offset: [f32; 2],
    win: [f32; 2],
    tile_origin: [f32; 2],
    tile_size: [f32; 2],
}

const UNIFORM_STRIDE: u64 = 256;

const SHADER: &str = r#"
struct Uniforms {
    scale: vec2<f32>,
    offset: vec2<f32>,
    win: vec2<f32>,
    tile_origin: vec2<f32>,
    tile_size: vec2<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32) -> VsOut {
    var corner = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 1.0),
    );
    let c = corner[vi];
    let img_px = u.tile_origin + c * u.tile_size;
    let px = img_px * u.scale + u.offset;
    let ndc = vec2<f32>(
        px.x / u.win.x * 2.0 - 1.0,
        1.0 - px.y / u.win.y * 2.0,
    );
    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = c;
    return out;
}

@fragment
fn fs(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(tex, samp, in.uv);
}
"#;

struct Tile {
    origin: [f32; 2],
    size: [f32; 2],
    bind_group: wgpu::BindGroup,
    _texture: wgpu::Texture,
}

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    uniform_buf: Option<wgpu::Buffer>,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    tiles: Vec<Tile>,
    img_size: (u32, u32),
}

impl Renderer {
    pub async fn new(
        window: Arc<Window>,
        display: winit::event_loop::OwnedDisplayHandle,
    ) -> Result<Self, String> {
        // Mesa's software Vulkan (lavapipe) can hang during adapter enumeration in
        // headless/remote containers. GL works everywhere and is plenty for one textured quad.
        let mut desc = if std::env::var_os("WGPU_BACKEND").is_some() {
            wgpu::InstanceDescriptor::new_without_display_handle_from_env()
        } else {
            let mut d = wgpu::InstanceDescriptor::new_without_display_handle();
            d.backends = wgpu::Backends::GL;
            d
        };
        desc.display = Some(Box::new(display));
        let instance = wgpu::Instance::new(desc);
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("create surface: {e}"))?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .map_err(|e| format!("no adapter: {e}"))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default())
            .await
            .map_err(|e| format!("request device: {e}"))?;

        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("surface not supported by adapter")?;
        let caps = surface.get_capabilities(&adapter);
        if let Some(fmt) = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
        {
            config.format = fmt;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        config.desired_maximum_frame_latency = 2;
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("peekapic shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("peekapic bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: Some(
                            wgpu::BufferSize::new(std::mem::size_of::<Uniforms>() as u64).unwrap(),
                        ),
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("peekapic layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("peekapic pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("peekapic sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            uniform_buf: None,
            bind_group_layout,
            sampler,
            tiles: Vec::new(),
            img_size: (0, 0),
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub fn upload_image(&mut self, width: u32, height: u32, rgba: &[u8]) {
        let max_dim = self.device.limits().max_texture_dimension_2d.max(1);
        let cols = width.div_ceil(max_dim);
        let rows = height.div_ceil(max_dim);
        let tile_count = (cols * rows) as u64;

        let uniform_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("peekapic uniforms"),
            size: tile_count * UNIFORM_STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut tiles = Vec::with_capacity(tile_count as usize);
        for ty in 0..rows {
            let y0 = ty * max_dim;
            let th = (height - y0).min(max_dim);
            for tx in 0..cols {
                let x0 = tx * max_dim;
                let tw = (width - x0).min(max_dim);

                let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("peekapic image"),
                    size: wgpu::Extent3d {
                        width: tw,
                        height: th,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });

                let tile_data;
                let pixels: &[u8] = if cols == 1 && rows == 1 {
                    rgba
                } else {
                    let row_bytes = (tw * 4) as usize;
                    let mut data = Vec::with_capacity(row_bytes * th as usize);
                    for row in 0..th {
                        let start = (((y0 + row) * width + x0) * 4) as usize;
                        data.extend_from_slice(&rgba[start..start + row_bytes]);
                    }
                    tile_data = data;
                    &tile_data
                };

                self.queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    pixels,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(tw * 4),
                        rows_per_image: Some(th),
                    },
                    wgpu::Extent3d {
                        width: tw,
                        height: th,
                        depth_or_array_layers: 1,
                    },
                );

                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("peekapic bg"),
                    layout: &self.bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &uniform_buf,
                                offset: 0,
                                size: wgpu::BufferSize::new(
                                    std::mem::size_of::<Uniforms>() as u64,
                                ),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                    ],
                });

                tiles.push(Tile {
                    origin: [x0 as f32, y0 as f32],
                    size: [tw as f32, th as f32],
                    bind_group,
                    _texture: texture,
                });
            }
        }

        self.uniform_buf = Some(uniform_buf);
        self.tiles = tiles;
        self.img_size = (width, height);
    }

    pub fn render(&mut self, scale: f64, offset: (f64, f64)) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            _ => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        if let Some(uniform_buf) = &self.uniform_buf {
            let mut data = vec![0u8; self.tiles.len() * UNIFORM_STRIDE as usize];
            for (i, tile) in self.tiles.iter().enumerate() {
                let uniforms = Uniforms {
                    scale: [scale as f32, scale as f32],
                    offset: [offset.0 as f32, offset.1 as f32],
                    win: [self.config.width as f32, self.config.height as f32],
                    tile_origin: tile.origin,
                    tile_size: tile.size,
                };
                let start = i * UNIFORM_STRIDE as usize;
                data[start..start + std::mem::size_of::<Uniforms>()]
                    .copy_from_slice(bytemuck::bytes_of(&uniforms));
            }
            self.queue.write_buffer(uniform_buf, 0, &data);
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("peekapic encoder"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("peekapic pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !self.tiles.is_empty() {
                pass.set_pipeline(&self.pipeline);
                for (i, tile) in self.tiles.iter().enumerate() {
                    pass.set_bind_group(0, &tile.bind_group, &[(i as u64 * UNIFORM_STRIDE) as u32]);
                    pass.draw(0..6, 0..1);
                }
            }
        }
        self.queue.submit(Some(encoder.finish()));
        frame.present();
    }
}
