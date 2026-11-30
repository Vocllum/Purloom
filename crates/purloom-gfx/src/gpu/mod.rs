mod atlas;
mod blur;
mod encoder;
mod ir;
mod tess;

use std::sync::Arc;
use std::time::Instant;

use tiny_skia::{IntSize, Pixmap};

use crate::scene::{canonical_f32_bits, hash_rect, hash_scene, FnvHasher};
use crate::{
    Color, FrameScene, Image, OverlayScene, RasterError, RetainedLayer, WgpuPowerPreference,
    WgpuPresentMode,
};

use atlas::GpuAtlas;
use blur::{BlurPipelines, RenderTargets};
use encoder::{EncodedPass, GpuOp, SceneEncoder};
pub use ir::GpuFrameTimings;
use ir::{AtlasQuadInstance, BlurUniform, PathVertex, SdfQuadInstance, ViewportUniform};
use tess::PathTessellator;

const SHADER_SOURCE: &str = include_str!("shaders.wgsl");

/// Shared `wgpu` instance, adapter, device, and queue usable across windows and headless targets.
pub struct GpuContext {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter_info: wgpu::AdapterInfo,
}

impl GpuContext {
    pub fn new(power: WgpuPowerPreference) -> Result<Self, RasterError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY | wgpu::Backends::GL,
            ..Default::default()
        });
        let pref = match power {
            WgpuPowerPreference::LowPower => wgpu::PowerPreference::LowPower,
            WgpuPowerPreference::HighPerformance => wgpu::PowerPreference::HighPerformance,
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: pref,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::None,
                compatible_surface: None,
                force_fallback_adapter: true,
            }))
        })
        .map_err(|e| RasterError::Backend(format!("no suitable wgpu adapter found: {e}")))?;

        let adapter_info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("purloom_wgpu_device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| RasterError::Backend(format!("failed to create wgpu device: {e}")))?;

        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            adapter_info,
        })
    }

    pub fn adapter_name(&self) -> &str {
        &self.adapter_info.name
    }

    pub fn backend_name(&self) -> String {
        format!("{:?}", self.adapter_info.backend)
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Creates a `GpuSurface` bound directly to a native window (`Arc<winit::window::Window>`).
    pub fn create_surface<W>(
        &self,
        window: Arc<W>,
        width: u32,
        height: u32,
        present_mode: WgpuPresentMode,
    ) -> Result<GpuSurface, RasterError>
    where
        W: wgpu::WindowHandle + 'static,
    {
        let surface = self
            .instance
            .create_surface(window)
            .map_err(|e| RasterError::Backend(format!("failed to create wgpu surface: {e}")))?;
        let caps = surface.get_capabilities(&self.adapter);
        if caps.formats.is_empty() {
            return Err(RasterError::Backend(
                "wgpu surface reports no supported texture formats".to_owned(),
            ));
        }
        // Prefer non-sRGB Bgra8Unorm/Rgba8Unorm so straight sRGB UI colors match Figma hex values directly.
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| {
                matches!(
                    f,
                    wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                )
            })
            .unwrap_or(caps.formats[0]);
        let desired_mode = match present_mode {
            WgpuPresentMode::Fifo => wgpu::PresentMode::Fifo,
            WgpuPresentMode::Mailbox => wgpu::PresentMode::Mailbox,
            WgpuPresentMode::Immediate => wgpu::PresentMode::Immediate,
        };
        let mode = if caps.present_modes.contains(&desired_mode) {
            desired_mode
        } else {
            wgpu::PresentMode::Fifo
        };
        let alpha_mode = caps
            .alpha_modes
            .first()
            .copied()
            .unwrap_or(wgpu::CompositeAlphaMode::Opaque);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&self.device, &config);

        Ok(GpuSurface { surface, config })
    }
}

/// Configured `wgpu::Surface` attached to an OS window with automatic resize & lost-surface recovery.
pub struct GpuSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

impl GpuSurface {
    pub fn format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    pub fn resize(&mut self, ctx: &GpuContext, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.config.width != w || self.config.height != h {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&ctx.device, &self.config);
        }
    }

    pub fn reconfigure(&self, ctx: &GpuContext) {
        self.surface.configure(&ctx.device, &self.config);
    }
}

/// Hardware `wgpu` 2D UI renderer supporting analytic SDF shadows/inner-shadows, shader-side
/// rounded clips, R8 glyph atlas, tessellated vector paths, Dual Kawase backdrop blur, and
/// decoupled high-frequency overlays (playheads & live meters).
pub struct GpuRenderer {
    ctx: Arc<GpuContext>,
    shader: wgpu::ShaderModule,
    viewport_buf: wgpu::Buffer,
    viewport_bg: wgpu::BindGroup,
    sdf_pipeline: wgpu::RenderPipeline,
    atlas_pipeline: wgpu::RenderPipeline,
    path_pipeline: wgpu::RenderPipeline,
    blur_pipelines: BlurPipelines,
    present_pipeline: Option<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    linear_sampler: wgpu::Sampler,
    atlas: GpuAtlas,
    tess: PathTessellator,
    targets: Option<RenderTargets>,
    sdf_buf: Option<(wgpu::Buffer, usize)>,
    atlas_buf: Option<(wgpu::Buffer, usize)>,
    path_buf: Option<(wgpu::Buffer, usize)>,
    overlay_sdf_buf: Option<(wgpu::Buffer, usize)>,
    overlay_atlas_buf: Option<(wgpu::Buffer, usize)>,
    overlay_path_buf: Option<(wgpu::Buffer, usize)>,
    static_pass: EncodedPass,
    overlay_pass: EncodedPass,
    last_static_sig: Option<u64>,
    last_viewport: (u32, u32),
    last_scale_bits: u32,
    last_bg: Option<Color>,
    backdrop_blur_enabled: bool,
    last_timings: GpuFrameTimings,
}

impl GpuRenderer {
    pub fn new(ctx: Arc<GpuContext>) -> Self {
        let device = ctx.device();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("purloom_gfx_shaders"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SOURCE.into()),
        });

        let viewport_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purloom_viewport_uniform"),
            size: std::mem::size_of::<ViewportUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let viewport_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("purloom_viewport_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let viewport_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("purloom_viewport_bg"),
            layout: &viewport_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: viewport_buf.as_entire_binding(),
            }],
        });

        let atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("purloom_atlas_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("purloom_linear_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let nearest_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("purloom_nearest_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let atlas = GpuAtlas::new(device, &atlas_bgl, &linear_sampler, &nearest_sampler);

        let sdf_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purloom_sdf_pl"),
            bind_group_layouts: &[&viewport_bgl],
            push_constant_ranges: &[],
        });
        let sdf_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("purloom_sdf_pipeline"),
            layout: Some(&sdf_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_sdf_quad"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[SdfQuadInstance::vertex_buffer_layout()],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_sdf_quad"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let atlas_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purloom_atlas_pl"),
            bind_group_layouts: &[&viewport_bgl, &atlas_bgl],
            push_constant_ranges: &[],
        });
        let atlas_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("purloom_atlas_pipeline"),
            layout: Some(&atlas_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_atlas_quad"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[AtlasQuadInstance::vertex_buffer_layout()],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_atlas_quad"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let path_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("purloom_path_pipeline"),
            layout: Some(&sdf_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_path"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[PathVertex::vertex_buffer_layout()],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_path"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let blur_pipelines = BlurPipelines::new(device, &shader);

        Self {
            ctx,
            shader,
            viewport_buf,
            viewport_bg,
            sdf_pipeline,
            atlas_pipeline,
            path_pipeline,
            blur_pipelines,
            present_pipeline: None,
            linear_sampler,
            atlas,
            tess: PathTessellator::new(),
            targets: None,
            sdf_buf: None,
            atlas_buf: None,
            path_buf: None,
            overlay_sdf_buf: None,
            overlay_atlas_buf: None,
            overlay_path_buf: None,
            static_pass: EncodedPass::default(),
            overlay_pass: EncodedPass::default(),
            last_static_sig: None,
            last_viewport: (0, 0),
            last_scale_bits: 0,
            last_bg: None,
            backdrop_blur_enabled: true,
            last_timings: GpuFrameTimings::default(),
        }
    }

    pub fn context(&self) -> &Arc<GpuContext> {
        &self.ctx
    }

    pub fn set_backdrop_blur_enabled(&mut self, enabled: bool) {
        if self.backdrop_blur_enabled != enabled {
            self.backdrop_blur_enabled = enabled;
            self.last_static_sig = None;
        }
    }

    pub fn invalidate(&mut self) {
        self.last_static_sig = None;
    }

    pub fn last_timings(&self) -> GpuFrameTimings {
        self.last_timings
    }

    fn ensure_targets(&mut self, width: u32, height: u32) {
        let needs_new = self
            .targets
            .as_ref()
            .is_none_or(|t| t.width != width || t.height != height);
        if needs_new {
            self.targets = Some(RenderTargets::new(self.ctx.device(), width, height));
            self.last_static_sig = None;
        }
    }

    fn ensure_present_pipeline(&mut self, format: wgpu::TextureFormat) {
        let needs = self
            .present_pipeline
            .as_ref()
            .is_none_or(|(f, _)| *f != format);
        if needs {
            let pipe = self.blur_pipelines.create_present_pipeline(
                self.ctx.device(),
                &self.shader,
                format,
            );
            self.present_pipeline = Some((format, pipe));
        }
    }

    /// Renders `frame` to a live OS window `GpuSurface` and presents it immediately.
    pub fn render_to_surface(
        &mut self,
        surface: &mut GpuSurface,
        frame: &FrameScene,
        theme_epoch: u64,
        playhead_color: Color,
    ) -> Result<GpuFrameTimings, RasterError> {
        let width = frame.width();
        let height = frame.height();
        if width == 0 || height == 0 {
            return Err(RasterError::Size);
        }
        surface.resize(&self.ctx, width, height);
        let format = surface.format();
        self.ensure_targets(width, height);
        self.ensure_present_pipeline(format);

        let t0 = Instant::now();
        let (static_hit, blur_passes) =
            self.prepare_frame_passes(frame, theme_epoch, playhead_color);
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let output = match surface.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                surface.reconfigure(&self.ctx);
                surface
                    .surface
                    .get_current_texture()
                    .map_err(|e| RasterError::Backend(format!("wgpu surface retry failed: {e}")))?
            }
            Err(wgpu::SurfaceError::Timeout) => {
                return Ok(self.last_timings);
            }
            Err(e) => {
                return Err(RasterError::Backend(format!("wgpu surface error: {e}")));
            }
        };
        let swap_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let srgb_present = format.is_srgb();

        let (draw_calls, executed_blurs) = self.submit_gpu_work(
            frame.base.background(),
            static_hit,
            Some(&swap_view),
            srgb_present,
        );
        output.present();
        let submit_us = t_sub.elapsed().as_micros() as u64;

        let timings = GpuFrameTimings {
            encode_us,
            submit_us,
            total_us: t0.elapsed().as_micros() as u64,
            draw_calls,
            sdf_instances: (self.static_pass.sdf_quads.len() + self.overlay_pass.sdf_quads.len())
                as u32,
            atlas_instances: (self.static_pass.atlas_quads.len()
                + self.overlay_pass.atlas_quads.len()) as u32,
            path_vertices: (self.static_pass.path_verts.len() + self.overlay_pass.path_verts.len())
                as u32,
            blur_passes: executed_blurs.max(blur_passes),
            atlas_uploads: self.atlas.uploads_this_frame(),
            static_cache_hit: static_hit,
        };
        self.last_timings = timings;
        Ok(timings)
    }

    /// Presents ONLY an updated high-frequency overlay (playheads, meters, drag ghosts) atop the
    /// already-cached GPU `scene_tex` with ZERO static scene re-encoding or re-rendering.
    pub fn render_overlay_to_surface(
        &mut self,
        surface: &mut GpuSurface,
        overlay: &OverlayScene,
        scale: f32,
    ) -> Result<GpuFrameTimings, RasterError> {
        let Some(targets) = &self.targets else {
            return Err(RasterError::Backend(
                "cannot present overlay before first static frame".to_owned(),
            ));
        };
        let (width, height) = (targets.width, targets.height);
        surface.resize(&self.ctx, width, height);
        let format = surface.format();
        self.ensure_present_pipeline(format);

        let t0 = Instant::now();
        self.atlas.begin_frame();
        self.overlay_pass.clear();
        {
            let mut enc = SceneEncoder::new(
                (width, height),
                scale,
                self.backdrop_blur_enabled,
                self.ctx.queue(),
                &mut self.atlas,
                &mut self.tess,
                &mut self.overlay_pass,
            );
            enc.encode_overlay_scene(overlay);
        }
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let output = match surface.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                surface.reconfigure(&self.ctx);
                surface
                    .surface
                    .get_current_texture()
                    .map_err(|e| RasterError::Backend(format!("wgpu surface retry failed: {e}")))?
            }
            Err(wgpu::SurfaceError::Timeout) => return Ok(self.last_timings),
            Err(e) => return Err(RasterError::Backend(format!("wgpu surface error: {e}"))),
        };
        let swap_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let (draw_calls, _) = self.submit_gpu_work(
            Color::rgb(0, 0, 0),
            true,
            Some(&swap_view),
            format.is_srgb(),
        );
        output.present();
        let submit_us = t_sub.elapsed().as_micros() as u64;

        let timings = GpuFrameTimings {
            encode_us,
            submit_us,
            total_us: t0.elapsed().as_micros() as u64,
            draw_calls,
            sdf_instances: self.overlay_pass.sdf_quads.len() as u32,
            atlas_instances: self.overlay_pass.atlas_quads.len() as u32,
            path_vertices: self.overlay_pass.path_verts.len() as u32,
            blur_passes: 0,
            atlas_uploads: self.atlas.uploads_this_frame(),
            static_cache_hit: true,
        };
        self.last_timings = timings;
        Ok(timings)
    }

    /// Renders `frame` offscreen on GPU and blocks until GPU completion without CPU pixel readback.
    pub fn render_headless_no_readback(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
        playhead_color: Color,
    ) -> Result<GpuFrameTimings, RasterError> {
        let width = frame.width();
        let height = frame.height();
        if width == 0 || height == 0 {
            return Err(RasterError::Size);
        }
        self.ensure_targets(width, height);
        let t0 = Instant::now();
        let (static_hit, blur_passes) =
            self.prepare_frame_passes(frame, theme_epoch, playhead_color);
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let (draw_calls, executed_blurs) =
            self.submit_gpu_work(frame.base.background(), static_hit, None, false);
        let _ = self.ctx.device().poll(wgpu::PollType::Wait);
        let submit_us = t_sub.elapsed().as_micros() as u64;

        let timings = GpuFrameTimings {
            encode_us,
            submit_us,
            total_us: t0.elapsed().as_micros() as u64,
            draw_calls,
            sdf_instances: (self.static_pass.sdf_quads.len() + self.overlay_pass.sdf_quads.len())
                as u32,
            atlas_instances: (self.static_pass.atlas_quads.len()
                + self.overlay_pass.atlas_quads.len()) as u32,
            path_vertices: (self.static_pass.path_verts.len() + self.overlay_pass.path_verts.len())
                as u32,
            blur_passes: executed_blurs.max(blur_passes),
            atlas_uploads: self.atlas.uploads_this_frame(),
            static_cache_hit: static_hit,
        };
        self.last_timings = timings;
        Ok(timings)
    }

    /// Renders `frame` on GPU into an offscreen RGBA8 texture and reads pixels back into `Image`.
    pub fn render_headless(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
        playhead_color: Color,
    ) -> Result<(Image, GpuFrameTimings), RasterError> {
        let width = frame.width();
        let height = frame.height();
        if width == 0 || height == 0 {
            return Err(RasterError::Size);
        }
        self.ensure_targets(width, height);
        self.ensure_present_pipeline(wgpu::TextureFormat::Rgba8Unorm);

        let t0 = Instant::now();
        let (static_hit, blur_passes) =
            self.prepare_frame_passes(frame, theme_epoch, playhead_color);
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        // Composite onto a dedicated output texture (so scene_tex stays clean without baked overlay).
        let readback_tex = self.ctx.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("purloom_headless_out"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let out_view = readback_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let (draw_calls, executed_blurs) =
            self.submit_gpu_work(frame.base.background(), static_hit, Some(&out_view), false);

        let bytes_per_row = align_to(width * 4, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buf_size = u64::from(bytes_per_row) * u64::from(height);
        let staging = self.ctx.device().create_buffer(&wgpu::BufferDescriptor {
            label: Some("purloom_readback_staging"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self
            .ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("purloom_readback_copy"),
            });
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &readback_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        self.ctx.queue().submit(Some(enc.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.ctx.device().poll(wgpu::PollType::Wait);
        rx.recv()
            .map_err(|e| RasterError::Backend(format!("readback channel closed: {e}")))?
            .map_err(|e| RasterError::Backend(format!("readback map failed: {e}")))?;

        let mapped = slice.get_mapped_range();
        let row_bytes = (width * 4) as usize;
        let mut pixels = vec![0u8; row_bytes * height as usize];
        for row in 0..height as usize {
            let src_start = row * bytes_per_row as usize;
            let dst_start = row * row_bytes;
            pixels[dst_start..dst_start + row_bytes]
                .copy_from_slice(&mapped[src_start..src_start + row_bytes]);
        }
        drop(mapped);
        staging.unmap();
        let submit_us = t_sub.elapsed().as_micros() as u64;

        let size = IntSize::from_wh(width, height).ok_or(RasterError::Size)?;
        let pixmap = Pixmap::from_vec(pixels, size).ok_or(RasterError::Size)?;
        let timings = GpuFrameTimings {
            encode_us,
            submit_us,
            total_us: t0.elapsed().as_micros() as u64,
            draw_calls,
            sdf_instances: (self.static_pass.sdf_quads.len() + self.overlay_pass.sdf_quads.len())
                as u32,
            atlas_instances: (self.static_pass.atlas_quads.len()
                + self.overlay_pass.atlas_quads.len()) as u32,
            path_vertices: (self.static_pass.path_verts.len() + self.overlay_pass.path_verts.len())
                as u32,
            blur_passes: executed_blurs.max(blur_passes),
            atlas_uploads: self.atlas.uploads_this_frame(),
            static_cache_hit: static_hit,
        };
        self.last_timings = timings;
        Ok((Image::from_pixmap(pixmap), timings))
    }

    fn prepare_frame_passes(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
        playhead_color: Color,
    ) -> (bool, u32) {
        let width = frame.width();
        let height = frame.height();
        let scale = frame.scale();
        let scale_bits = canonical_f32_bits(scale);
        let bg = frame.base.background();
        let sig = compute_static_sig(
            hash_scene(&frame.base),
            &frame.layers,
            theme_epoch,
            self.backdrop_blur_enabled,
        );

        let static_hit = self.last_static_sig == Some(sig)
            && self.last_viewport == (width, height)
            && self.last_scale_bits == scale_bits
            && self.last_bg == Some(bg);

        self.atlas.begin_frame();

        if !static_hit {
            self.static_pass.clear();
            {
                let mut enc = SceneEncoder::new(
                    (width, height),
                    scale,
                    self.backdrop_blur_enabled,
                    self.ctx.queue(),
                    &mut self.atlas,
                    &mut self.tess,
                    &mut self.static_pass,
                );
                enc.encode_static(&frame.base, &frame.layers);
            }
            self.last_static_sig = Some(sig);
            self.last_viewport = (width, height);
            self.last_scale_bits = scale_bits;
            self.last_bg = Some(bg);
        }

        self.overlay_pass.clear();
        if !frame.overlay.is_empty() {
            let mut enc = SceneEncoder::new(
                (width, height),
                scale,
                self.backdrop_blur_enabled,
                self.ctx.queue(),
                &mut self.atlas,
                &mut self.tess,
                &mut self.overlay_pass,
            );
            enc.encode_high_freq_overlay(&frame.overlay, playhead_color);
        }
        (static_hit, 0)
    }

    fn submit_gpu_work(
        &mut self,
        bg: Color,
        static_hit: bool,
        present_target: Option<&wgpu::TextureView>,
        srgb_present: bool,
    ) -> (u32, u32) {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        let Some(targets) = &self.targets else {
            return (0, 0);
        };
        let (width, height) = (targets.width, targets.height);
        let vp_uniform = ViewportUniform::new(width, height, srgb_present);
        queue.write_buffer(&self.viewport_buf, 0, bytemuck::bytes_of(&vp_uniform));

        if !static_hit {
            upload_slice(
                device,
                queue,
                &mut self.sdf_buf,
                &self.static_pass.sdf_quads,
                "purloom_sdf_vb",
            );
            upload_slice(
                device,
                queue,
                &mut self.atlas_buf,
                &self.static_pass.atlas_quads,
                "purloom_atlas_vb",
            );
            upload_slice(
                device,
                queue,
                &mut self.path_buf,
                &self.static_pass.path_verts,
                "purloom_path_vb",
            );
        }
        if !self.overlay_pass.ops.is_empty() {
            upload_slice(
                device,
                queue,
                &mut self.overlay_sdf_buf,
                &self.overlay_pass.sdf_quads,
                "purloom_ov_sdf_vb",
            );
            upload_slice(
                device,
                queue,
                &mut self.overlay_atlas_buf,
                &self.overlay_pass.atlas_quads,
                "purloom_ov_atlas_vb",
            );
            upload_slice(
                device,
                queue,
                &mut self.overlay_path_buf,
                &self.overlay_pass.path_verts,
                "purloom_ov_path_vb",
            );
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("purloom_frame_encoder"),
        });
        let mut draw_calls = 0u32;
        let mut blur_passes = 0u32;

        // 1. Render static scene into `scene_tex` ONLY when static scene changed.
        if !static_hit {
            let clear = wgpu::Color {
                r: f64::from(bg.r * bg.a),
                g: f64::from(bg.g * bg.a),
                b: f64::from(bg.b * bg.a),
                a: f64::from(bg.a),
            };
            let ops = &self.static_pass.ops;
            let mut idx = 0usize;
            let mut first_pass = true;
            while idx < ops.len() || first_pass {
                let load_op = if first_pass {
                    first_pass = false;
                    wgpu::LoadOp::Clear(clear)
                } else {
                    wgpu::LoadOp::Load
                };
                // Emit consecutive non-blur draw ops inside one single render pass.
                {
                    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("purloom_scene_rpass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &targets.scene_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: load_op,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    while idx < ops.len() {
                        match &ops[idx] {
                            GpuOp::SdfQuads { range, scissor } => {
                                if let Some((buf, _)) = &self.sdf_buf {
                                    rpass.set_scissor_rect(
                                        scissor[0], scissor[1], scissor[2], scissor[3],
                                    );
                                    rpass.set_pipeline(&self.sdf_pipeline);
                                    rpass.set_bind_group(0, &self.viewport_bg, &[]);
                                    rpass.set_vertex_buffer(0, buf.slice(..));
                                    rpass.draw(0..6, range.clone());
                                    draw_calls += 1;
                                }
                                idx += 1;
                            }
                            GpuOp::AtlasQuads { range, scissor } => {
                                if let Some((buf, _)) = &self.atlas_buf {
                                    rpass.set_scissor_rect(
                                        scissor[0], scissor[1], scissor[2], scissor[3],
                                    );
                                    rpass.set_pipeline(&self.atlas_pipeline);
                                    rpass.set_bind_group(0, &self.viewport_bg, &[]);
                                    rpass.set_bind_group(1, self.atlas.bind_group(), &[]);
                                    rpass.set_vertex_buffer(0, buf.slice(..));
                                    rpass.draw(0..6, range.clone());
                                    draw_calls += 1;
                                }
                                idx += 1;
                            }
                            GpuOp::Paths { range, scissor } => {
                                if let Some((buf, _)) = &self.path_buf {
                                    rpass.set_scissor_rect(
                                        scissor[0], scissor[1], scissor[2], scissor[3],
                                    );
                                    rpass.set_pipeline(&self.path_pipeline);
                                    rpass.set_bind_group(0, &self.viewport_bg, &[]);
                                    rpass.set_vertex_buffer(0, buf.slice(..));
                                    rpass.draw(range.clone(), 0..1);
                                    draw_calls += 1;
                                }
                                idx += 1;
                            }
                            GpuOp::BackdropBlur { .. } => {
                                break;
                            }
                        }
                    }
                }
                if idx < ops.len() {
                    if let GpuOp::BackdropBlur {
                        region,
                        clip_rect,
                        clip_radius,
                        radius_px,
                    } = ops[idx]
                    {
                        blur_passes += self.blur_pipelines.execute_backdrop_blur(
                            device,
                            queue,
                            &mut encoder,
                            targets,
                            &self.linear_sampler,
                            region,
                            clip_rect,
                            clip_radius,
                            radius_px,
                        );
                        draw_calls += blur_passes;
                        idx += 1;
                    }
                }
            }
        }

        // 2. Present `scene_tex` (or persistent `overlay_tex` when HighFreqOverlay is active) to swapchain/readback target.
        if let Some(target_view) = present_target {
            let source_view = if self.overlay_pass.ops.is_empty() {
                &targets.scene_view
            } else {
                encoder.copy_texture_to_texture(
                    targets.scene_tex.as_image_copy(),
                    targets.overlay_tex.as_image_copy(),
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("purloom_overlay_rpass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.overlay_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                draw_calls += self.emit_overlay_ops(&mut rpass);
                &targets.overlay_view
            };
            if let Some((_, present_pipe)) = &self.present_pipeline {
                let u = BlurUniform {
                    texel_size: [1.0 / width as f32, 1.0 / height as f32],
                    offset: 1.0,
                    opacity: 1.0,
                    region: [0.0, 0.0, width as f32, height as f32],
                    clip_rect: [0.0; 4],
                    clip_radius: 0.0,
                    srgb_encode: if srgb_present { 1.0 } else { 0.0 },
                    _pad0: 0.0,
                    _pad1: 0.0,
                };
                queue.write_buffer(&self.blur_pipelines.uniform_buf, 0, bytemuck::bytes_of(&u));
                let present_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("purloom_present_bg"),
                    layout: &self.blur_pipelines.bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.blur_pipelines.uniform_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(source_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&self.linear_sampler),
                        },
                    ],
                });
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("purloom_present_rpass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target_view,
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
                });
                rpass.set_pipeline(present_pipe);
                rpass.set_bind_group(0, &present_bg, &[]);
                rpass.draw(0..3, 0..1);
                draw_calls += 1;
            }
        }

        queue.submit(Some(encoder.finish()));
        (draw_calls, blur_passes)
    }

    fn emit_overlay_ops<'a>(&'a self, rpass: &mut wgpu::RenderPass<'a>) -> u32 {
        let mut draws = 0u32;
        for op in &self.overlay_pass.ops {
            match op {
                GpuOp::SdfQuads { range, scissor } => {
                    if let Some((buf, _)) = &self.overlay_sdf_buf {
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_pipeline(&self.sdf_pipeline);
                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                        rpass.set_vertex_buffer(0, buf.slice(..));
                        rpass.draw(0..6, range.clone());
                        draws += 1;
                    }
                }
                GpuOp::AtlasQuads { range, scissor } => {
                    if let Some((buf, _)) = &self.overlay_atlas_buf {
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_pipeline(&self.atlas_pipeline);
                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                        rpass.set_bind_group(1, self.atlas.bind_group(), &[]);
                        rpass.set_vertex_buffer(0, buf.slice(..));
                        rpass.draw(0..6, range.clone());
                        draws += 1;
                    }
                }
                GpuOp::Paths { range, scissor } => {
                    if let Some((buf, _)) = &self.overlay_path_buf {
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_pipeline(&self.path_pipeline);
                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                        rpass.set_vertex_buffer(0, buf.slice(..));
                        rpass.draw(range.clone(), 0..1);
                        draws += 1;
                    }
                }
                GpuOp::BackdropBlur { .. } => {}
            }
        }
        draws
    }
}

fn upload_slice<T: bytemuck::Pod>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    slot: &mut Option<(wgpu::Buffer, usize)>,
    data: &[T],
    label: &str,
) {
    if data.is_empty() {
        return;
    }
    let bytes = bytemuck::cast_slice(data);
    let needed = bytes.len();
    let realloc = slot.as_ref().is_none_or(|(_, cap)| *cap < needed);
    if realloc {
        let cap = needed.next_power_of_two().max(4096);
        let buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: cap as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        *slot = Some((buf, cap));
    }
    if let Some((buf, _)) = slot.as_ref() {
        queue.write_buffer(buf, 0, bytes);
    }
}

fn compute_static_sig(
    base_hash: u64,
    layers: &[RetainedLayer],
    theme_id: u64,
    backdrop_blur_enabled: bool,
) -> u64 {
    let mut h = FnvHasher::new();
    h.write_u64(base_hash);
    h.write_u64(theme_id);
    h.write_u8(u8::from(backdrop_blur_enabled));
    h.write_u64(layers.len() as u64);
    for layer in layers {
        h.write_u64(layer.id.raw());
        h.write_u64(layer.content_hash);
        hash_rect(&mut h, layer.bounds);
    }
    h.finish()
}

const fn align_to(value: u32, alignment: u32) -> u32 {
    let rem = value % alignment;
    if rem == 0 {
        value
    } else {
        value + (alignment - rem)
    }
}
