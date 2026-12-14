use std::num::NonZeroU64;

use super::encoder::MAX_BLUR_OPS_PER_FRAME;
use super::ir::BlurUniform;

pub(crate) const MAX_BLUR_PASSES_PER_FRAME: usize = MAX_BLUR_OPS_PER_FRAME * 4;

pub struct OverlayTarget {
    pub tex: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub present_bg: wgpu::BindGroup,
}

/// Offscreen color target + Dual Kawase half/quarter-res blur pyramid for D29 backdrop glass.
pub struct RenderTargets {
    pub width: u32,
    pub height: u32,
    pub scene_tex: wgpu::Texture,
    pub scene_view: wgpu::TextureView,
    pub overlay_target: Option<OverlayTarget>,
    pub _blur_half_a_tex: wgpu::Texture,
    pub blur_half_a_view: wgpu::TextureView,
    pub _blur_half_b_tex: wgpu::Texture,
    pub blur_half_b_view: wgpu::TextureView,
    pub _blur_quarter_tex: wgpu::Texture,
    pub blur_quarter_view: wgpu::TextureView,
    pub blur_scene_bg: wgpu::BindGroup,
    pub blur_half_a_bg: wgpu::BindGroup,
    pub blur_quarter_bg: wgpu::BindGroup,
    pub blur_half_b_bg: wgpu::BindGroup,
    pub present_scene_bg: wgpu::BindGroup,
}

impl RenderTargets {
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        blur: &BlurPipelines,
        sampler: &wgpu::Sampler,
    ) -> Self {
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
        let (blur_half_a_tex, blur_half_a_view) =
            make("purloom_blur_half_a", hw, hh, wgpu::TextureUsages::empty());
        let (blur_half_b_tex, blur_half_b_view) =
            make("purloom_blur_half_b", hw, hh, wgpu::TextureUsages::empty());
        let (blur_quarter_tex, blur_quarter_view) =
            make("purloom_blur_quarter", qw, qh, wgpu::TextureUsages::empty());

        let blur_scene_bg = blur.create_bind_group(
            device,
            "purloom_blur_scene_bg",
            &blur.uniform_ring,
            &scene_view,
            sampler,
        );
        let blur_half_a_bg = blur.create_bind_group(
            device,
            "purloom_blur_half_a_bg",
            &blur.uniform_ring,
            &blur_half_a_view,
            sampler,
        );
        let blur_quarter_bg = blur.create_bind_group(
            device,
            "purloom_blur_quarter_bg",
            &blur.uniform_ring,
            &blur_quarter_view,
            sampler,
        );
        let blur_half_b_bg = blur.create_bind_group(
            device,
            "purloom_blur_half_b_bg",
            &blur.uniform_ring,
            &blur_half_b_view,
            sampler,
        );
        let present_scene_bg = blur.create_bind_group(
            device,
            "purloom_present_scene_bg",
            &blur.present_uniform_buf,
            &scene_view,
            sampler,
        );

        Self {
            width: w,
            height: h,
            scene_tex,
            scene_view,
            overlay_target: None,
            _blur_half_a_tex: blur_half_a_tex,
            blur_half_a_view,
            _blur_half_b_tex: blur_half_b_tex,
            blur_half_b_view,
            _blur_quarter_tex: blur_quarter_tex,
            blur_quarter_view,
            blur_scene_bg,
            blur_half_a_bg,
            blur_quarter_bg,
            blur_half_b_bg,
            present_scene_bg,
        }
    }

    pub fn ensure_overlay(
        &mut self,
        device: &wgpu::Device,
        blur: &BlurPipelines,
        sampler: &wgpu::Sampler,
    ) -> &OverlayTarget {
        if self.overlay_target.is_none() {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("purloom_overlay_color"),
                size: wgpu::Extent3d {
                    width: self.width,
                    height: self.height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let present_bg = blur.create_bind_group(
                device,
                "purloom_present_overlay_bg",
                &blur.present_uniform_buf,
                &view,
                sampler,
            );
            self.overlay_target = Some(OverlayTarget {
                tex,
                view,
                present_bg,
            });
        }
        self.overlay_target
            .as_ref()
            .expect("overlay_target initialized")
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
    pub uniform_ring: wgpu::Buffer,
    pub uniform_stride: usize,
    pub present_uniform_buf: wgpu::Buffer,
}

impl BlurPipelines {
    pub fn new(device: &wgpu::Device, shader: &wgpu::ShaderModule) -> Self {
        let uniform_size = std::mem::size_of::<BlurUniform>();
        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(1) as usize;
        let uniform_stride = align_up_usize(uniform_size, min_align);

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("purloom_blur_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(uniform_size as u64),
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

        let uniform_ring = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purloom_blur_uniform_ring"),
            size: (MAX_BLUR_PASSES_PER_FRAME * uniform_stride) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let present_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("purloom_present_uniform"),
            size: uniform_size as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            bind_group_layout,
            kawase_down,
            kawase_up,
            blit_region,
            uniform_ring,
            uniform_stride,
            present_uniform_buf,
        }
    }

    pub fn create_bind_group(
        &self,
        device: &wgpu::Device,
        label: &str,
        uniform_buf: &wgpu::Buffer,
        src_view: &wgpu::TextureView,
        sampler: &wgpu::Sampler,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: uniform_buf,
                        offset: 0,
                        size: NonZeroU64::new(std::mem::size_of::<BlurUniform>() as u64),
                    }),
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
        })
    }

    pub fn create_present_pipeline(
        &self,
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        target_format: wgpu::TextureFormat,
        over_tide: bool,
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
                entry_point: Some(if over_tide {
                    "fs_tide_present"
                } else {
                    "fs_present"
                }),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: over_tide.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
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
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        targets: &RenderTargets,
        slot_cursor: &mut u32,
        region: [f32; 4],
        clip_rect: [f32; 4],
        clip_radius: f32,
        radius_px: f32,
        scissor: [u32; 4],
    ) -> u32 {
        let blit_scissor = clamp_scissor(scissor, targets.width, targets.height);
        if blit_scissor[2] == 0 || blit_scissor[3] == 0 {
            return 0;
        }
        let passes_needed = if radius_px >= 6.0 { 4 } else { 3 };
        if (*slot_cursor as usize) + (passes_needed as usize) > MAX_BLUR_PASSES_PER_FRAME {
            return 0;
        }

        let (hw, hh) = targets.half_size();
        let (qw, qh) = targets.quarter_size();
        let offset = (radius_px * 0.22).clamp(0.75, 4.5);
        let pad_up_full = if radius_px >= 6.0 {
            (offset * 8.0 + 4.0).ceil()
        } else {
            (offset * 4.0 + 2.0).ceil()
        };
        let pad_down2_full = if radius_px >= 6.0 {
            (offset * 2.2 + 2.0).ceil()
        } else {
            0.0
        };
        let half_a_sc = padded_scissor(blit_scissor, pad_up_full + pad_down2_full + 4.0, hw, hh, 2);
        let quarter_sc = padded_scissor(blit_scissor, pad_up_full + 4.0, qw, qh, 4);
        let half_b_sc = padded_scissor(blit_scissor, 4.0, hw, hh, 2);

        // Pass 1: scene_tex -> blur_half_a (downsample)
        self.run_fullscreen_pass(
            queue,
            encoder,
            &self.kawase_down,
            &targets.blur_scene_bg,
            &targets.blur_half_a_view,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            half_a_sc,
            slot_cursor,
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

        if radius_px >= 6.0 {
            // Pass 2: blur_half_a -> blur_quarter (downsample)
            self.run_fullscreen_pass(
                queue,
                encoder,
                &self.kawase_down,
                &targets.blur_half_a_bg,
                &targets.blur_quarter_view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                quarter_sc,
                slot_cursor,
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
                queue,
                encoder,
                &self.kawase_up,
                &targets.blur_quarter_bg,
                &targets.blur_half_b_view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                half_b_sc,
                slot_cursor,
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
        } else {
            // Pass 2: blur_half_a -> blur_half_b (upsample)
            self.run_fullscreen_pass(
                queue,
                encoder,
                &self.kawase_up,
                &targets.blur_half_a_bg,
                &targets.blur_half_b_view,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                half_b_sc,
                slot_cursor,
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
        }

        // Final Pass: blit blurred backdrop strictly inside region + rounded clip + scissor back onto scene_tex
        let eff_clip = if clip_rect[2] > 0.0 && clip_rect[3] > 0.0 {
            clip_rect
        } else {
            region
        };
        self.run_fullscreen_pass(
            queue,
            encoder,
            &self.blit_region,
            &targets.blur_half_b_bg,
            &targets.scene_view,
            wgpu::LoadOp::Load,
            blit_scissor,
            slot_cursor,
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

        passes_needed
    }

    #[allow(clippy::too_many_arguments)]
    fn run_fullscreen_pass(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        src_bg: &wgpu::BindGroup,
        dst_view: &wgpu::TextureView,
        load_op: wgpu::LoadOp<wgpu::Color>,
        scissor: [u32; 4],
        slot_cursor: &mut u32,
        uniform: BlurUniform,
    ) {
        let slot = *slot_cursor;
        *slot_cursor += 1;
        let dyn_offset = slot * self.uniform_stride as u32;
        queue.write_buffer(
            &self.uniform_ring,
            u64::from(dyn_offset),
            bytemuck::bytes_of(&uniform),
        );
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("purloom_blur_rpass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: dst_view,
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
        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
        rpass.set_pipeline(pipeline);
        rpass.set_bind_group(0, src_bg, &[dyn_offset]);
        rpass.draw(0..3, 0..1);
    }
}

#[inline]
const fn align_up_usize(value: usize, alignment: usize) -> usize {
    let rem = value % alignment;
    if rem == 0 {
        value
    } else {
        value + (alignment - rem)
    }
}

#[inline]
fn clamp_scissor(sc: [u32; 4], max_w: u32, max_h: u32) -> [u32; 4] {
    let x0 = sc[0].min(max_w);
    let y0 = sc[1].min(max_h);
    let x1 = sc[0].saturating_add(sc[2]).min(max_w);
    let y1 = sc[1].saturating_add(sc[3]).min(max_h);
    if x1 > x0 && y1 > y0 {
        [x0, y0, x1 - x0, y1 - y0]
    } else {
        [0, 0, 0, 0]
    }
}

#[inline]
fn padded_scissor(
    base_full: [u32; 4],
    pad_full: f32,
    target_w: u32,
    target_h: u32,
    div: u32,
) -> [u32; 4] {
    let d = div as f32;
    let x0 = ((base_full[0] as f32 - pad_full).max(0.0) / d).floor() as u32;
    let y0 = ((base_full[1] as f32 - pad_full).max(0.0) / d).floor() as u32;
    let x1 = ((base_full[0].saturating_add(base_full[2]) as f32 + pad_full) / d).ceil() as u32;
    let y1 = ((base_full[1].saturating_add(base_full[3]) as f32 + pad_full) / d).ceil() as u32;
    let cx0 = x0.min(target_w);
    let cy0 = y0.min(target_h);
    let cx1 = x1.max(cx0).min(target_w);
    let cy1 = y1.max(cy0).min(target_h);
    if cx1 > cx0 && cy1 > cy0 {
        [cx0, cy0, cx1 - cx0, cy1 - cy0]
    } else {
        [0, 0, target_w, target_h]
    }
}
