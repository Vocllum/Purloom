mod atlas;
mod blur;
mod encoder;
mod ir;
mod tess;

use std::sync::Arc;
use std::time::Instant;

use tiny_skia::{IntSize, Pixmap};

use crate::scene::{canonical_f32_bits, hash_rect, hash_scene_static, FnvHasher};
use crate::{
    Color, FrameScene, Image, OverlayScene, RasterError, Rect, RetainedLayer, WgpuPowerPreference,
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

    pub fn supports_render_target_readback(&self, format: wgpu::TextureFormat) -> bool {
        self.adapter
            .get_texture_format_features(format)
            .allowed_usages
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC)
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

        Ok(GpuSurface {
            surface,
            config,
            needs_redraw: false,
        })
    }
}

/// Configured `wgpu::Surface` attached to an OS window with automatic resize & lost-surface recovery.
pub struct GpuSurface {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    needs_redraw: bool,
}

impl GpuSurface {
    pub fn needs_redraw(&self) -> bool {
        self.needs_redraw
    }

    fn next_texture(
        &mut self,
        ctx: &GpuContext,
    ) -> Result<Option<wgpu::SurfaceTexture>, RasterError> {
        self.needs_redraw = false;
        let result = match self.surface.get_current_texture() {
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.reconfigure(ctx);
                self.surface.get_current_texture()
            }
            other => other,
        };
        match result {
            Ok(output) => Ok(Some(output)),
            Err(wgpu::SurfaceError::Timeout) => {
                self.needs_redraw = true;
                Ok(None)
            }
            Err(error) => Err(RasterError::Backend(format!("wgpu surface error: {error}"))),
        }
    }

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

struct OverlayTargetPipelines {
    sdf: wgpu::RenderPipeline,
    atlas: wgpu::RenderPipeline,
    path: wgpu::RenderPipeline,
}

struct PresentPipelines {
    format: wgpu::TextureFormat,
    present: wgpu::RenderPipeline,
    over_backdrop: Option<wgpu::RenderPipeline>,
    overlay: Option<OverlayTargetPipelines>,
}

/// Hardware `wgpu` 2D UI renderer supporting analytic SDF shadows/inner-shadows, shader-side
/// rounded clips, R8 glyph atlas, tessellated vector paths, Dual Kawase backdrop blur, and
/// decoupled high-frequency overlays (playheads & live meters).
pub struct GpuRenderer {
    ctx: Arc<GpuContext>,
    shader: wgpu::ShaderModule,
    sdf_pl: wgpu::PipelineLayout,
    atlas_pl: wgpu::PipelineLayout,
    viewport_buf: wgpu::Buffer,
    viewport_bg: wgpu::BindGroup,
    sdf_pipeline: wgpu::RenderPipeline,
    atlas_pipeline: wgpu::RenderPipeline,
    path_pipeline: wgpu::RenderPipeline,
    blur_pipelines: BlurPipelines,
    present_pipeline: Option<PresentPipelines>,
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
    cached_foreground_only: bool,
    static_upload_pending: bool,
    overlay_pass: EncodedPass,
    last_overlay_occluders: Vec<Rect>,
    last_static_sig: Option<u64>,
    last_viewport: (u32, u32),
    last_scale_bits: u32,
    last_bg: Option<Color>,
    last_backdrop_time_bits: Option<u32>,
    last_backdrop_time: Option<f32>,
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

        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                multisampled: false,
                view_dimension: wgpu::TextureViewDimension::D2,
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let atlas_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("purloom_atlas_bgl"),
            entries: &[texture(0), texture(1), sampler(2), sampler(3), texture(4)],
        });

        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("purloom_linear_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let repeat_linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("purloom_repeat_linear_sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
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

        let atlas = GpuAtlas::new(
            device,
            atlas_bgl.clone(),
            linear_sampler.clone(),
            repeat_linear_sampler,
            nearest_sampler,
        );

        let sdf_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purloom_sdf_pl"),
            bind_group_layouts: &[&viewport_bgl],
            push_constant_ranges: &[],
        });
        let atlas_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purloom_atlas_pl"),
            bind_group_layouts: &[&viewport_bgl, &atlas_bgl],
            push_constant_ranges: &[],
        });
        let (sdf_pipeline, atlas_pipeline, path_pipeline) = create_draw_pipelines(
            device,
            &shader,
            &sdf_pl,
            &atlas_pl,
            wgpu::TextureFormat::Rgba8Unorm,
        );

        let blur_pipelines = BlurPipelines::new(device, &shader);

        Self {
            ctx,
            shader,
            sdf_pl,
            atlas_pl,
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
            cached_foreground_only: false,
            static_upload_pending: false,
            overlay_pass: EncodedPass::default(),
            last_overlay_occluders: Vec::new(),
            last_static_sig: None,
            last_viewport: (0, 0),
            last_scale_bits: 0,
            last_bg: None,
            last_backdrop_time_bits: None,
            last_backdrop_time: None,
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
            self.targets = Some(RenderTargets::new(
                self.ctx.device(),
                width,
                height,
                &self.blur_pipelines,
                &self.linear_sampler,
            ));
            self.last_static_sig = None;
            self.last_backdrop_time_bits = None;
        }
    }

    fn ensure_present_pipeline(&mut self, format: wgpu::TextureFormat) {
        let needs = self
            .present_pipeline
            .as_ref()
            .is_none_or(|p| p.format != format);
        if needs {
            let device = self.ctx.device();
            let present =
                self.blur_pipelines
                    .create_present_pipeline(device, &self.shader, format, false);
            let overlay = if !format.is_srgb() && format != wgpu::TextureFormat::Rgba8Unorm {
                let (sdf, atlas, path) = create_draw_pipelines(
                    device,
                    &self.shader,
                    &self.sdf_pl,
                    &self.atlas_pl,
                    format,
                );
                Some(OverlayTargetPipelines { sdf, atlas, path })
            } else {
                None
            };
            self.present_pipeline = Some(PresentPipelines {
                format,
                present,
                over_backdrop: None,
                overlay,
            });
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
        let (static_hit, backdrop_dirty, blur_passes) =
            self.prepare_frame_passes(frame, theme_epoch, playhead_color);
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let Some(output) = surface.next_texture(&self.ctx)? else {
            return Ok(self.last_timings);
        };
        let swap_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let srgb_present = format.is_srgb();
        let backdrop_time = self.last_backdrop_time;

        let (draw_calls, executed_blurs) = self.submit_gpu_work(
            frame.base.background(),
            static_hit,
            backdrop_dirty,
            backdrop_time,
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
        let backdrop_time = self.last_backdrop_time;
        self.render_overlay_and_backdrop_to_surface(surface, overlay, scale, backdrop_time)
    }

    /// Presents an updated high-frequency overlay and optional `backdrop_time_sec` override atop
    /// the cached `static_pass` GPU buffers with ZERO static CPU re-encoding or vertex uploads.
    pub fn render_overlay_and_backdrop_to_surface(
        &mut self,
        surface: &mut GpuSurface,
        overlay: &OverlayScene,
        scale: f32,
        backdrop_time_sec: Option<f32>,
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
        if !overlay.is_empty() {
            let mut enc = SceneEncoder::new(
                (width, height),
                scale,
                self.backdrop_blur_enabled,
                self.ctx.device(),
                self.ctx.queue(),
                &mut self.atlas,
                &mut self.tess,
                &mut self.overlay_pass,
            );
            if self.last_overlay_occluders.is_empty() {
                enc.encode_overlay_scene(overlay);
            } else {
                let occluded = overlay.occluded(&self.last_overlay_occluders, scale);
                if !occluded.is_empty() {
                    enc.encode_overlay_scene(&occluded);
                }
            }
        }
        let backdrop_time = backdrop_time_sec.filter(|t| t.is_finite());
        let backdrop_bits = backdrop_time.map(canonical_f32_bits);
        let backdrop_dirty =
            self.static_pass.has_backdrop && backdrop_bits != self.last_backdrop_time_bits;
        self.last_backdrop_time = backdrop_time;
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let Some(output) = surface.next_texture(&self.ctx)? else {
            return Ok(self.last_timings);
        };
        let swap_view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bg = self.last_bg.unwrap_or(Color::rgb(0, 0, 0));
        let static_hit = !self.static_upload_pending;
        let (draw_calls, executed_blurs) = self.submit_gpu_work(
            bg,
            static_hit,
            backdrop_dirty,
            backdrop_time,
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
            blur_passes: executed_blurs,
            atlas_uploads: self.atlas.uploads_this_frame(),
            static_cache_hit: static_hit,
        };
        self.last_timings = timings;
        Ok(timings)
    }

    /// Headless equivalent of `render_overlay_and_backdrop_to_surface` for fast-path testing.
    pub fn render_overlay_and_backdrop_headless(
        &mut self,
        overlay: &OverlayScene,
        scale: f32,
        backdrop_time_sec: Option<f32>,
    ) -> Result<(Image, GpuFrameTimings), RasterError> {
        self.render_overlay_and_backdrop_headless_with_format(
            overlay,
            scale,
            backdrop_time_sec,
            wgpu::TextureFormat::Rgba8Unorm,
        )
    }

    /// Headless equivalent of `render_overlay_and_backdrop_to_surface` targeting an explicit texture format.
    pub fn render_overlay_and_backdrop_headless_with_format(
        &mut self,
        overlay: &OverlayScene,
        scale: f32,
        backdrop_time_sec: Option<f32>,
        format: wgpu::TextureFormat,
    ) -> Result<(Image, GpuFrameTimings), RasterError> {
        let Some(targets) = &self.targets else {
            return Err(RasterError::Backend(
                "cannot present overlay before first static frame".to_owned(),
            ));
        };
        let (width, height) = (targets.width, targets.height);
        self.ensure_present_pipeline(format);

        let t0 = Instant::now();
        self.atlas.begin_frame();
        self.overlay_pass.clear();
        if !overlay.is_empty() {
            let mut enc = SceneEncoder::new(
                (width, height),
                scale,
                self.backdrop_blur_enabled,
                self.ctx.device(),
                self.ctx.queue(),
                &mut self.atlas,
                &mut self.tess,
                &mut self.overlay_pass,
            );
            if self.last_overlay_occluders.is_empty() {
                enc.encode_overlay_scene(overlay);
            } else {
                let occluded = overlay.occluded(&self.last_overlay_occluders, scale);
                if !occluded.is_empty() {
                    enc.encode_overlay_scene(&occluded);
                }
            }
        }
        let backdrop_time = backdrop_time_sec.filter(|t| t.is_finite());
        let backdrop_bits = backdrop_time.map(canonical_f32_bits);
        let backdrop_dirty =
            self.static_pass.has_backdrop && backdrop_bits != self.last_backdrop_time_bits;
        self.last_backdrop_time = backdrop_time;
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let readback_tex = self.create_headless_readback_texture(width, height, format);
        let out_view = readback_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let bg = self.last_bg.unwrap_or(Color::rgb(0, 0, 0));
        let static_hit = !self.static_upload_pending;
        let (draw_calls, executed_blurs) = self.submit_gpu_work(
            bg,
            static_hit,
            backdrop_dirty,
            backdrop_time,
            Some(&out_view),
            format.is_srgb(),
        );
        let image = self.readback_texture(&readback_tex, width, height, format)?;
        let submit_us = t_sub.elapsed().as_micros() as u64;

        let timings = GpuFrameTimings {
            encode_us,
            submit_us,
            total_us: t0.elapsed().as_micros() as u64,
            draw_calls,
            sdf_instances: self.overlay_pass.sdf_quads.len() as u32,
            atlas_instances: self.overlay_pass.atlas_quads.len() as u32,
            path_vertices: self.overlay_pass.path_verts.len() as u32,
            blur_passes: executed_blurs,
            atlas_uploads: self.atlas.uploads_this_frame(),
            static_cache_hit: static_hit,
        };
        self.last_timings = timings;
        Ok((image, timings))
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
        let (static_hit, backdrop_dirty, blur_passes) =
            self.prepare_frame_passes(frame, theme_epoch, playhead_color);
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let backdrop_time = self.last_backdrop_time;
        let (draw_calls, executed_blurs) = self.submit_gpu_work(
            frame.base.background(),
            static_hit,
            backdrop_dirty,
            backdrop_time,
            None,
            false,
        );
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
        self.render_headless_with_format(
            frame,
            theme_epoch,
            playhead_color,
            wgpu::TextureFormat::Rgba8Unorm,
        )
    }

    /// Renders `frame` on GPU into an offscreen texture of `format` and reads pixels back into RGBA8 `Image`.
    pub fn render_headless_with_format(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
        playhead_color: Color,
        format: wgpu::TextureFormat,
    ) -> Result<(Image, GpuFrameTimings), RasterError> {
        let width = frame.width();
        let height = frame.height();
        if width == 0 || height == 0 {
            return Err(RasterError::Size);
        }
        self.ensure_targets(width, height);
        self.ensure_present_pipeline(format);

        let t0 = Instant::now();
        let (static_hit, backdrop_dirty, blur_passes) =
            self.prepare_frame_passes(frame, theme_epoch, playhead_color);
        let encode_us = t0.elapsed().as_micros() as u64;

        let t_sub = Instant::now();
        let readback_tex = self.create_headless_readback_texture(width, height, format);
        let out_view = readback_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let backdrop_time = self.last_backdrop_time;
        let (draw_calls, executed_blurs) = self.submit_gpu_work(
            frame.base.background(),
            static_hit,
            backdrop_dirty,
            backdrop_time,
            Some(&out_view),
            format.is_srgb(),
        );
        let image = self.readback_texture(&readback_tex, width, height, format)?;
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
        Ok((image, timings))
    }

    fn create_headless_readback_texture(
        &self,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> wgpu::Texture {
        self.ctx.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("purloom_headless_out"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    fn readback_texture(
        &self,
        readback_tex: &wgpu::Texture,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<Image, RasterError> {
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
                texture: readback_tex,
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

        if matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            for px in pixels.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        }

        let size = IntSize::from_wh(width, height).ok_or(RasterError::Size)?;
        let pixmap = Pixmap::from_vec(pixels, size).ok_or(RasterError::Size)?;
        Ok(Image::from_pixmap(pixmap))
    }

    fn prepare_frame_passes(
        &mut self,
        frame: &FrameScene,
        theme_epoch: u64,
        playhead_color: Color,
    ) -> (bool, bool, u32) {
        let width = frame.width();
        let height = frame.height();
        let scale = frame.scale();
        let scale_bits = canonical_f32_bits(scale);
        let bg = frame.base.background();
        let backdrop_time = frame.backdrop_time_sec.filter(|t| t.is_finite());
        let backdrop_bits = backdrop_time.map(canonical_f32_bits);
        let sig = compute_static_sig(
            hash_scene_static(&frame.base, backdrop_time.is_some()),
            &frame.layers,
            theme_epoch,
            self.backdrop_blur_enabled,
        );

        let static_hit = !self.static_upload_pending
            && self.last_static_sig == Some(sig)
            && self.last_viewport == (width, height)
            && self.last_scale_bits == scale_bits
            && self.last_bg == Some(bg);
        let backdrop_dirty = if static_hit {
            self.static_pass.has_backdrop && backdrop_bits != self.last_backdrop_time_bits
        } else {
            false
        };

        self.atlas.begin_frame();

        if !static_hit {
            self.static_pass.clear();
            if let Some(masks) = &frame.overlay_warmup {
                for mask in masks.iter() {
                    let _ = self.atlas.resolve_mask(self.ctx.queue(), mask);
                }
            }
            {
                let mut enc = SceneEncoder::new(
                    (width, height),
                    scale,
                    self.backdrop_blur_enabled,
                    self.ctx.device(),
                    self.ctx.queue(),
                    &mut self.atlas,
                    &mut self.tess,
                    &mut self.static_pass,
                );
                enc.encode_static(&frame.base, &frame.layers);
            }
            self.last_static_sig = Some(sig);
            self.static_upload_pending = true;
            self.last_viewport = (width, height);
            self.last_scale_bits = scale_bits;
            self.last_bg = Some(bg);
        }
        self.last_backdrop_time = backdrop_time;
        self.last_overlay_occluders.clear();
        self.last_overlay_occluders.extend(
            frame
                .overlay_occluders
                .iter()
                .copied()
                .filter(|r| !r.is_empty()),
        );

        self.overlay_pass.clear();
        if !frame.overlay.is_empty() {
            let mut enc = SceneEncoder::new(
                (width, height),
                scale,
                self.backdrop_blur_enabled,
                self.ctx.device(),
                self.ctx.queue(),
                &mut self.atlas,
                &mut self.tess,
                &mut self.overlay_pass,
            );
            if self.last_overlay_occluders.is_empty() {
                enc.encode_high_freq_overlay(&frame.overlay, playhead_color);
            } else {
                let occluded = frame.overlay.occluded(&self.last_overlay_occluders, scale);
                if !occluded.is_empty() {
                    enc.encode_high_freq_overlay(&occluded, playhead_color);
                }
            }
        }
        (static_hit, backdrop_dirty, 0)
    }

    #[allow(clippy::too_many_arguments)]
    fn submit_gpu_work(
        &mut self,
        bg: Color,
        static_hit: bool,
        backdrop_dirty: bool,
        backdrop_time: Option<f32>,
        present_target: Option<&wgpu::TextureView>,
        srgb_present: bool,
    ) -> (u32, u32) {
        let device = self.ctx.device();
        let queue = self.ctx.queue();
        if self.targets.is_none() {
            return (0, 0);
        }
        let (width, height) = {
            let t = self.targets.as_ref().expect("targets checked");
            (t.width, t.height)
        };
        let vp_uniform = ViewportUniform::new(width, height, srgb_present, backdrop_time);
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
        let mut blur_slot_cursor = 0u32;

        let desk = wgpu::Color {
            r: f64::from(bg.r * bg.a),
            g: f64::from(bg.g * bg.a),
            b: f64::from(bg.b * bg.a),
            a: f64::from(bg.a),
        };
        let foreground_only = static_hit
            && present_target.is_some()
            && !srgb_present
            && backdrop_time.is_some()
            && self.present_pipeline.as_ref().is_some_and(|p| {
                matches!(
                    p.format,
                    wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Bgra8Unorm
                )
            })
            && (self.cached_foreground_only
                || (backdrop_dirty && self.static_pass.can_cache_tide_foreground(width, height)));
        if foreground_only {
            let pp = self
                .present_pipeline
                .as_mut()
                .expect("present format checked");
            pp.over_backdrop.get_or_insert_with(|| {
                self.blur_pipelines
                    .create_present_pipeline(device, &self.shader, pp.format, true)
            });
        }
        let redraw_scene = !static_hit
            || self.cached_foreground_only != foreground_only
            || (backdrop_dirty && !foreground_only);
        self.cached_foreground_only = foreground_only;

        {
            let targets = self.targets.as_ref().expect("targets checked");
            if redraw_scene {
                let clear = if foreground_only {
                    wgpu::Color {
                        a: 0.0,
                        ..wgpu::Color::WHITE
                    }
                } else {
                    desk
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
                                        let start = if foreground_only && idx == 0 {
                                            1
                                        } else {
                                            range.start
                                        };
                                        if start < range.end {
                                            rpass.set_pipeline(&self.sdf_pipeline);
                                            rpass.set_bind_group(0, &self.viewport_bg, &[]);
                                            rpass.set_vertex_buffer(0, buf.slice(..));
                                            rpass.draw(0..6, start..range.end);
                                            draw_calls += 1;
                                        }
                                    }
                                    idx += 1;
                                }
                                GpuOp::AtlasQuads {
                                    range,
                                    scissor,
                                    backdrop_slot,
                                } => {
                                    if let Some((buf, _)) = &self.atlas_buf {
                                        let bg = backdrop_slot
                                            .and_then(|s| self.atlas.backdrop_bind_group(s))
                                            .unwrap_or_else(|| self.atlas.bind_group());
                                        rpass.set_scissor_rect(
                                            scissor[0], scissor[1], scissor[2], scissor[3],
                                        );
                                        rpass.set_pipeline(&self.atlas_pipeline);
                                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                                        rpass.set_bind_group(1, bg, &[]);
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
                            scissor,
                        } = ops[idx]
                        {
                            let executed = self.blur_pipelines.execute_backdrop_blur(
                                queue,
                                &mut encoder,
                                targets,
                                &mut blur_slot_cursor,
                                region,
                                clip_rect,
                                clip_radius,
                                radius_px,
                                scissor,
                            );
                            blur_passes += executed;
                            draw_calls += executed;
                            idx += 1;
                        }
                    }
                }
            }
        }

        // 2. Present `scene_tex` to swapchain/readback target.
        //    When `!srgb_present`, compose HighFreqOverlay directly inside `present_rpass`
        //    (eliminating 33 MB `overlay_tex` copy & `overlay_rpass` VRAM traffic at 4K).
        if let Some(target_view) = present_target {
            if let Some(pp) = &self.present_pipeline {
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
                queue.write_buffer(
                    &self.blur_pipelines.present_uniform_buf,
                    0,
                    bytemuck::bytes_of(&u),
                );

                if !srgb_present {
                    let targets = self.targets.as_ref().expect("targets checked");
                    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("purloom_present_rpass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(if foreground_only {
                                    desk
                                } else {
                                    wgpu::Color::TRANSPARENT
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    let (sdf_pipe, atlas_pipe, path_pipe) = if let Some(ov_pipes) = &pp.overlay {
                        (&ov_pipes.sdf, &ov_pipes.atlas, &ov_pipes.path)
                    } else {
                        (
                            &self.sdf_pipeline,
                            &self.atlas_pipeline,
                            &self.path_pipeline,
                        )
                    };
                    if foreground_only {
                        let (buf, _) = self.sdf_buf.as_ref().expect("validated Tide batch");
                        rpass.set_pipeline(sdf_pipe);
                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                        rpass.set_vertex_buffer(0, buf.slice(..));
                        rpass.draw(0..6, 0..1);
                        draw_calls += 1;
                        rpass.set_pipeline(pp.over_backdrop.as_ref().expect("foreground pipeline"));
                    } else {
                        rpass.set_pipeline(&pp.present);
                    }
                    rpass.set_bind_group(0, &targets.present_scene_bg, &[0]);
                    rpass.draw(0..3, 0..1);
                    draw_calls += 1;

                    if !self.overlay_pass.ops.is_empty() {
                        draw_calls += self.emit_overlay_ops_with_pipelines(
                            &mut rpass, sdf_pipe, atlas_pipe, path_pipe,
                        );
                    }
                } else if self.overlay_pass.ops.is_empty() {
                    let targets = self.targets.as_ref().expect("targets checked");
                    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("purloom_present_rpass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    rpass.set_pipeline(&pp.present);
                    rpass.set_bind_group(0, &targets.present_scene_bg, &[0]);
                    rpass.draw(0..3, 0..1);
                    draw_calls += 1;
                } else {
                    {
                        let targets = self.targets.as_mut().expect("targets checked");
                        let _ = targets.ensure_overlay(
                            device,
                            &self.blur_pipelines,
                            &self.linear_sampler,
                        );
                    }
                    let targets = self.targets.as_ref().expect("targets checked");
                    let overlay_target = targets
                        .overlay_target
                        .as_ref()
                        .expect("overlay_target initialized");
                    encoder.copy_texture_to_texture(
                        targets.scene_tex.as_image_copy(),
                        overlay_target.tex.as_image_copy(),
                        wgpu::Extent3d {
                            width,
                            height,
                            depth_or_array_layers: 1,
                        },
                    );
                    {
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("purloom_overlay_rpass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &overlay_target.view,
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
                        draw_calls += self.emit_overlay_ops_with_pipelines(
                            &mut rpass,
                            &self.sdf_pipeline,
                            &self.atlas_pipeline,
                            &self.path_pipeline,
                        );
                    }
                    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("purloom_present_rpass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    rpass.set_pipeline(&pp.present);
                    rpass.set_bind_group(0, &overlay_target.present_bg, &[0]);
                    rpass.draw(0..3, 0..1);
                    draw_calls += 1;
                }
            }
        }

        queue.submit(Some(encoder.finish()));
        self.static_upload_pending = false;
        self.last_backdrop_time_bits = backdrop_time.map(canonical_f32_bits);
        (draw_calls, blur_passes)
    }

    fn emit_overlay_ops_with_pipelines<'a>(
        &'a self,
        rpass: &mut wgpu::RenderPass<'a>,
        sdf_pipe: &'a wgpu::RenderPipeline,
        atlas_pipe: &'a wgpu::RenderPipeline,
        path_pipe: &'a wgpu::RenderPipeline,
    ) -> u32 {
        let mut draws = 0u32;
        for op in &self.overlay_pass.ops {
            match op {
                GpuOp::SdfQuads { range, scissor } => {
                    if let Some((buf, _)) = &self.overlay_sdf_buf {
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_pipeline(sdf_pipe);
                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                        rpass.set_vertex_buffer(0, buf.slice(..));
                        rpass.draw(0..6, range.clone());
                        draws += 1;
                    }
                }
                GpuOp::AtlasQuads {
                    range,
                    scissor,
                    backdrop_slot,
                } => {
                    if let Some((buf, _)) = &self.overlay_atlas_buf {
                        let bg = backdrop_slot
                            .and_then(|s| self.atlas.backdrop_bind_group(s))
                            .unwrap_or_else(|| self.atlas.bind_group());
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_pipeline(atlas_pipe);
                        rpass.set_bind_group(0, &self.viewport_bg, &[]);
                        rpass.set_bind_group(1, bg, &[]);
                        rpass.set_vertex_buffer(0, buf.slice(..));
                        rpass.draw(0..6, range.clone());
                        draws += 1;
                    }
                }
                GpuOp::Paths { range, scissor } => {
                    if let Some((buf, _)) = &self.overlay_path_buf {
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_pipeline(path_pipe);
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

fn create_draw_pipelines(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    sdf_pl: &wgpu::PipelineLayout,
    atlas_pl: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
) -> (
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
    wgpu::RenderPipeline,
) {
    let sdf = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("purloom_sdf_pipeline"),
        layout: Some(sdf_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_sdf_quad"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[SdfQuadInstance::vertex_buffer_layout()],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_sdf_quad"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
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
    let atlas = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("purloom_atlas_pipeline"),
        layout: Some(atlas_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_atlas_quad"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[AtlasQuadInstance::vertex_buffer_layout()],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_atlas_quad"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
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
    let path = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("purloom_path_pipeline"),
        layout: Some(sdf_pl),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_path"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[PathVertex::vertex_buffer_layout()],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_path"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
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
    (sdf, atlas, path)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Scene};

    fn try_context() -> Option<Arc<GpuContext>> {
        GpuContext::new(WgpuPowerPreference::HighPerformance)
            .or_else(|_| GpuContext::new(WgpuPowerPreference::LowPower))
            .ok()
            .map(Arc::new)
    }

    #[test]
    fn skipped_surface_frame_does_not_leave_tide_with_unsubmitted_vertices() {
        let Some(ctx) = try_context() else {
            eprintln!("skipping gpu timeout test: no wgpu adapter available");
            return;
        };
        let mut renderer = GpuRenderer::new(ctx);
        let ink = Color::rgb(221, 72, 13);
        let mut base = Scene::with_scale(128, 80, 1.0, Color::rgb(22, 47, 65));
        base.push(Command::BackdropShader {
            rect: Rect::new(0.0, 0.0, 128.0, 80.0),
            radius: 0.0,
            variant: 3,
            time_sec: 0.0,
            primary: Color::rgb(100, 204, 236),
            secondary: Color::rgb(10, 25, 60),
        });
        for x in [4.0, 32.0, 60.0, 88.0] {
            let rect = Rect::new(x, 5.0, 18.0, 10.0);
            base.push(Command::PushClip(rect));
            base.push(Command::Rect {
                rect,
                radius: 0.0,
                color: ink,
            });
            base.push(Command::PopClip);
        }
        let mut frame = FrameScene::new(base);
        frame.backdrop_time_sec = Some(1.0);
        renderer.ensure_targets(128, 80);
        renderer.ensure_present_pipeline(wgpu::TextureFormat::Rgba8Unorm);
        let (hit, _, _) = renderer.prepare_frame_passes(&frame, 1, ink);
        assert!(!hit);
        let (image, timing) = renderer
            .render_overlay_and_backdrop_headless(&OverlayScene::new(), 1.0, Some(2.0))
            .unwrap();
        assert!(!timing.static_cache_hit);
        assert_eq!(image.pixel(10, 10), Some([221, 72, 13, 255]));
        frame.backdrop_time_sec = Some(3.0);
        let (hit, dirty, _) = renderer.prepare_frame_passes(&frame, 1, ink);
        assert!(hit && dirty);
        let (later, timing) = renderer
            .render_overlay_and_backdrop_headless(&OverlayScene::new(), 1.0, Some(3.0))
            .unwrap();
        assert!(timing.static_cache_hit);
        assert!(!later.pixels_equal(&image));
        assert_eq!(later.pixel(10, 10), image.pixel(10, 10));
        let mut changed = frame.clone();
        changed.base.push(Command::Rect {
            rect: Rect::new(4.0, 5.0, 18.0, 10.0),
            radius: 0.0,
            color: Color::rgb(24, 233, 150),
        });
        let (hit, _, _) = renderer.prepare_frame_passes(&changed, 2, ink);
        assert!(!hit);
        let (fresh, timing) = renderer
            .render_overlay_and_backdrop_headless(&OverlayScene::new(), 1.0, Some(4.0))
            .unwrap();
        assert!(!timing.static_cache_hit);
        assert_eq!(fresh.pixel(10, 10), Some([24, 233, 150, 255]));
    }

    #[test]
    fn gpu_overlay_occluders_block_playhead_and_meters_while_preserving_static_cache() {
        let Some(ctx) = try_context() else {
            return;
        };
        let mut renderer = GpuRenderer::new(ctx);

        let peek = Rect::new(40.0, 40.0, 120.0, 80.0);
        let toast = Rect::new(170.0, 60.0, 24.0, 40.0);
        let peek_col = Color::rgb(0x28, 0x32, 0x40);
        let toast_col = Color::rgb(0x36, 0x42, 0x52);
        let playhead_col = Color::rgb(0xE0, 0xA0, 0x30);
        let meter_col = Color::rgb(0x40, 0xC8, 0x70);

        let mut base = Scene::with_scale(220, 160, 1.0, Color::rgb(0x12, 0x14, 0x18));
        base.push(Command::Rect {
            rect: peek,
            radius: 0.0,
            color: peek_col,
        });
        base.push(Command::Rect {
            rect: toast,
            radius: 0.0,
            color: toast_col,
        });

        let mut frame = FrameScene::new(base);
        frame
            .overlay
            .push_playhead(Rect::new(80.0, 10.0, 2.0, 140.0));
        frame
            .overlay
            .push_meter_bar(Rect::new(176.0, 20.0, 8.0, 120.0), meter_col);
        frame.overlay_occluders = vec![peek, toast];

        let (img1, t1) = renderer
            .render_headless(&frame, 1, playhead_col)
            .expect("gpu render 1");
        assert!(!t1.static_cache_hit);
        assert_eq!(img1.pixel(81, 20), Some([0xE0, 0xA0, 0x30, 0xFF]));
        assert_eq!(img1.pixel(81, 135), Some([0xE0, 0xA0, 0x30, 0xFF]));
        assert_eq!(img1.pixel(81, 80), Some([0x28, 0x32, 0x40, 0xFF]));
        assert_eq!(img1.pixel(180, 30), Some([0x40, 0xC8, 0x70, 0xFF]));
        assert_eq!(img1.pixel(180, 80), Some([0x36, 0x42, 0x52, 0xFF]));

        // Move playhead on FrameScene with identical static scene & occluders
        frame.overlay.playheads.clear();
        frame
            .overlay
            .push_playhead(Rect::new(100.0, 10.0, 2.0, 140.0));
        let (img2, t2) = renderer
            .render_headless(&frame, 1, playhead_col)
            .expect("gpu render 2");
        assert!(t2.static_cache_hit);
        assert!(t2.draw_calls <= 4);
        assert_eq!(t2.atlas_uploads, 0);
        assert_eq!(img2.pixel(101, 20), Some([0xE0, 0xA0, 0x30, 0xFF]));
        assert_eq!(img2.pixel(101, 80), Some([0x28, 0x32, 0x40, 0xFF]));

        // Fast-path OverlayScene update also respects last_overlay_occluders
        let mut ov3 = OverlayScene::new();
        ov3.push_playhead(Rect::new(120.0, 10.0, 2.0, 140.0), playhead_col);
        ov3.push_meter_bar(Rect::new(176.0, 20.0, 8.0, 120.0), meter_col);
        let (img3, t3) = renderer
            .render_overlay_and_backdrop_headless(&ov3, 1.0, None)
            .expect("gpu fast overlay render 3");
        assert!(t3.static_cache_hit);
        assert!(t3.draw_calls <= 4);
        assert_eq!(t3.atlas_uploads, 0);
        assert_eq!(img3.pixel(121, 20), Some([0xE0, 0xA0, 0x30, 0xFF]));
        assert_eq!(img3.pixel(121, 80), Some([0x28, 0x32, 0x40, 0xFF]));
        assert_eq!(img3.pixel(180, 80), Some([0x36, 0x42, 0x52, 0xFF]));
    }
}
