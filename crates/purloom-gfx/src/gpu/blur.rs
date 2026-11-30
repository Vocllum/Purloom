use super::ir::BlurUniform;

/// Offscreen color target + Dual Kawase half/quarter-res blur pyramid for D29 backdrop glass.
pub struct RenderTargets {
    pub width: u32,
    pub height: u32,
    pub scene_tex: wgpu::Texture,
    pub scene_view: wgpu::TextureView,
    pub overlay_tex: wgpu::Texture,
    pub overlay_view: wgpu::TextureView,
    pub _blur_half_a_tex: wgpu::Texture,
    pub blur_half_a_view: wgpu::TextureView,
    pub _blur_half_b_tex: wgpu::Texture,
    pub blur_half_b_view: wgpu::TextureView,
    pub _blur_quarter_tex: wgpu::Texture,
    pub blur_quarter_view: wgpu::TextureView,
}

impl RenderTargets {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let hw = (w / 2).max(1);
        let hh = (h / 2).max(1);
        let qw = (w / 4).max(1);
        let qh = (h / 4).max(1);

        let make = |label: &str, tw: u32, th: u32, extra_usage: wgpu::TextureUsages| {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: tw,
                    height: th,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | extra_usage,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            (tex, view)
        };

        let (scene_tex, scene_view) =
            make("purloom_scene_color", w, h, wgpu::TextureUsages::COPY_SRC);
        let (overlay_tex, overlay_view) = make(
            "purloom_overlay_color",
            w,
            h,
            wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        );
        let (blur_half_a_tex, blur_half_a_view) =
            make("purloom_blur_half_a", hw, hh, wgpu::TextureUsages::empty());
        let (blur_half_b_tex, blur_half_b_view) =
            make("purloom_blur_half_b", hw, hh, wgpu::TextureUsages::empty());
        let (blur_quarter_tex, blur_quarter_view) =
            make("purloom_blur_quarter", qw, qh, wgpu::TextureUsages::empty());

        Self {
            width: w,
            height: h,
            scene_tex,
            scene_view,
            overlay_tex,
            overlay_view,
            _blur_half_a_tex: blur_half_a_tex,
            blur_half_a_view,
            _blur_half_b_tex: blur_half_b_tex,
            blur_half_b_view,
            _blur_quarter_tex: blur_quarter_tex,
            blur_quarter_view,
        }
    }

    pub fn half_size(&self) -> (u32, u32) {
        ((self.width / 2).max(1), (self.height / 2).max(1))
    }

    pub fn quarter_size(&self) -> (u32, u32) {
        ((self.width / 4).max(1), (self.height / 4).max(1))
    }
}

pub struct BlurPipelines {
    pub bind_group_layout: wgpu::BindGroupLayout,
    pub kawase_down: wgpu::RenderPipeline,
    pub kawase_up: wgpu::RenderPipeline,
    pub blit_region: wgpu::RenderPipeline,
    pub uniform_buf: wgpu::Buffer,
}

impl BlurPipelines {
    pub fn new(device: &wgpu::Device, shader: &wgpu::ShaderModule) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("purloom_blur_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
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
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purloom_blur_pl"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let make_pipe = |label: &str, fs_entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(fs_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview: None,
                cache: None,
            })
        };

        let kawase_down = make_pipe("purloom_kawase_down", "fs_kawase_down", None);
        let kawase_up = make_pipe("purloom_kawase_up", "fs_kawase_up", None);
        let blit_region = make_pipe(
            "purloom_blit_region",
            "fs_blit_region",
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );

        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purloom_blur_uniform"),
            size: std::mem::size_of::<BlurUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            bind_group_layout,
            kawase_down,
            kawase_up,
            blit_region,
            uniform_buf,
        }
    }

    pub fn create_present_pipeline(
        &self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        target_format: wgpu::TextureFormat,
    ) -> wgpu::RenderPipeline {
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("purloom_present_pl"),
            bind_group_layouts: &[&self.bind_group_layout],
            push_constant_ranges: &[],
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("purloom_present_pipe"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_present"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn execute_backdrop_blur(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        targets: &RenderTargets,
        sampler: &wgpu::Sampler,
        region: [f32; 4],
        clip_rect: [f32; 4],
        clip_radius: f32,
        radius_px: f32,
    ) -> u32 {
        let (hw, hh) = targets.half_size();
        let (qw, qh) = targets.quarter_size();
        let offset = (radius_px * 0.22).clamp(0.75, 4.5);

        // Pass 1: scene_tex -> blur_half_a (downsample)
        self.run_fullscreen_pass(
            device,
            queue,
            encoder,
            &self.kawase_down,
            &targets.scene_view,
            &targets.blur_half_a_view,
            sampler,
            BlurUniform {
                texel_size: [1.0 / targets.width as f32, 1.0 / targets.height as f32],
                offset,
                opacity: 1.0,
                region,
                clip_rect,
                clip_radius,
                srgb_encode: 0.0,
                _pad0: 0.0,
                _pad1: 0.0,
            },
        );

        let blurred_source = if radius_px >= 6.0 {
            // Pass 2: blur_half_a -> blur_quarter (downsample)
            self.run_fullscreen_pass(
                device,
                queue,
                encoder,
                &self.kawase_down,
                &targets.blur_half_a_view,
                &targets.blur_quarter_view,
                sampler,
                BlurUniform {
                    texel_size: [1.0 / hw as f32, 1.0 / hh as f32],
                    offset: offset * 1.1,
                    opacity: 1.0,
                    region,
                    clip_rect,
                    clip_radius,
                    srgb_encode: 0.0,
                    _pad0: 0.0,
                    _pad1: 0.0,
                },
            );
            // Pass 3: blur_quarter -> blur_half_b (upsample)
            self.run_fullscreen_pass(
                device,
                queue,
                encoder,
                &self.kawase_up,
                &targets.blur_quarter_view,
                &targets.blur_half_b_view,
                sampler,
                BlurUniform {
                    texel_size: [1.0 / qw as f32, 1.0 / qh as f32],
                    offset,
                    opacity: 1.0,
                    region,
                    clip_rect,
                    clip_radius,
                    srgb_encode: 0.0,
                    _pad0: 0.0,
                    _pad1: 0.0,
                },
            );
            &targets.blur_half_b_view
        } else {
            // Pass 2: blur_half_a -> blur_half_b (upsample)
            self.run_fullscreen_pass(
                device,
                queue,
                encoder,
                &self.kawase_up,
                &targets.blur_half_a_view,
                &targets.blur_half_b_view,
                sampler,
                BlurUniform {
                    texel_size: [1.0 / hw as f32, 1.0 / hh as f32],
                    offset,
                    opacity: 1.0,
                    region,
                    clip_rect,
                    clip_radius,
                    srgb_encode: 0.0,
                    _pad0: 0.0,
                    _pad1: 0.0,
                },
            );
            &targets.blur_half_b_view
        };

        // Final Pass: blit blurred backdrop strictly inside region + rounded clip back onto scene_tex
        let eff_clip = if clip_rect[2] > 0.0 && clip_rect[3] > 0.0 {
            clip_rect
        } else {
            region
        };
        self.run_fullscreen_pass(
            device,
            queue,
            encoder,
            &self.blit_region,
            blurred_source,
            &targets.scene_view,
            sampler,
            BlurUniform {
                texel_size: [1.0 / hw as f32, 1.0 / hh as f32],
                offset: 1.0,
                opacity: 1.0,
                region,
                clip_rect: eff_clip,
                clip_radius,
                srgb_encode: 0.0,
                _pad0: 0.0,
                _pad1: 0.0,
            },
        );

        if radius_px >= 6.0 {
            4
        } else {
            3
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_fullscreen_pass(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        src_view: &wgpu::TextureView,
        dst_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
        uniform: BlurUniform,
    ) {
        // Each blur pass needs its own small uniform buffer because queue.write_buffer executes
        // before command buffer submission (overwriting one shared buffer would alias all passes).
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purloom_blur_pass_u"),
            size: std::mem::size_of::<BlurUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&ubuf, 0, bytemuck::bytes_of(&uniform));
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("purloom_blur_pass_bg"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("purloom_blur_rpass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst_view,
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
        rpass.set_pipeline(pipeline);
        rpass.set_bind_group(0, &bg, &[]);
        rpass.draw(0..3, 0..1);
    }
}
