use bytemuck::{Pod, Zeroable};

use crate::{Color, Rect};

pub const SDF_KIND_FILL: f32 = 0.0;
pub const SDF_KIND_OUTER_SHADOW: f32 = 1.0;
pub const SDF_KIND_INNER_SHADOW: f32 = 2.0;
pub const SDF_KIND_CIRCLE_ARC: f32 = 3.0;
pub const SDF_KIND_BACKDROP: f32 = 4.0;
pub const SDF_KIND_LINE: f32 = 5.0;
pub const SDF_KIND_BRUSHED_METAL: f32 = 6.0;
pub const SDF_KIND_CERAMIC_CAP: f32 = 7.0;
pub const SDF_KIND_CLIP_SAND: f32 = 8.0;
pub const SDF_KIND_CLIP_SEAGLASS: f32 = 9.0;

pub const ATLAS_MODE_R8_GLYPH: f32 = 0.0;
pub const ATLAS_MODE_R8_TILE: f32 = 1.0;
pub const ATLAS_MODE_RGBA_LINEAR: f32 = 2.0;
pub const ATLAS_MODE_RGBA_NEAREST: f32 = 3.0;
pub const ATLAS_MODE_RGBA_TILE: f32 = 4.0;

/// Per-frame GPU timing and draw statistics recorded by `GpuRenderer`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuFrameTimings {
    pub encode_us: u64,
    pub submit_us: u64,
    pub total_us: u64,
    pub draw_calls: u32,
    pub sdf_instances: u32,
    pub atlas_instances: u32,
    pub path_vertices: u32,
    pub blur_passes: u32,
    pub atlas_uploads: u32,
    pub static_cache_hit: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ViewportUniform {
    pub size: [f32; 2],
    pub inv_size: [f32; 2],
    pub flags: [f32; 4],
}

impl ViewportUniform {
    pub fn new(
        width: u32,
        height: u32,
        srgb_present: bool,
        backdrop_time_sec: Option<f32>,
    ) -> Self {
        let w = width.max(1) as f32;
        let h = height.max(1) as f32;
        let (override_active, override_time) = match backdrop_time_sec {
            Some(t) if t.is_finite() => (1.0, t),
            _ => (0.0, 0.0),
        };
        Self {
            size: [w, h],
            inv_size: [1.0 / w, 1.0 / h],
            flags: [
                if srgb_present { 1.0 } else { 0.0 },
                override_active,
                override_time,
                0.0,
            ],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SdfQuadInstance {
    pub bounds: [f32; 4],
    pub shape_rect: [f32; 4],
    pub radii: [f32; 4],
    pub clip_rect: [f32; 4],
    pub params: [f32; 4],
    pub color_a: [f32; 4],
    pub color_b: [f32; 4],
    pub aux: [f32; 4],
}

impl SdfQuadInstance {
    pub fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
            5 => Float32x4,
            6 => Float32x4,
            7 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct AtlasQuadInstance {
    pub bounds: [f32; 4],
    pub uv_rect: [f32; 4],
    pub clip_rect: [f32; 4],
    pub params: [f32; 4],
    pub color: [f32; 4],
}

impl AtlasQuadInstance {
    pub fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
            0 => Float32x4,
            1 => Float32x4,
            2 => Float32x4,
            3 => Float32x4,
            4 => Float32x4,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct PathVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
    pub clip_rect: [f32; 4],
    pub clip_radius: f32,
}

impl PathVertex {
    pub fn vertex_buffer_layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
            0 => Float32x2,
            1 => Float32x4,
            2 => Float32x4,
            3 => Float32,
        ];
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct BlurUniform {
    pub texel_size: [f32; 2],
    pub offset: f32,
    pub opacity: f32,
    pub region: [f32; 4],
    pub clip_rect: [f32; 4],
    pub clip_radius: f32,
    pub srgb_encode: f32,
    pub _pad0: f32,
    pub _pad1: f32,
}

#[inline]
pub fn color_to_array(c: Color) -> [f32; 4] {
    [
        c.r.clamp(0.0, 1.0),
        c.g.clamp(0.0, 1.0),
        c.b.clamp(0.0, 1.0),
        c.a.clamp(0.0, 1.0),
    ]
}

#[inline]
pub fn rect_to_dev(rect: Rect, scale: f32) -> [f32; 4] {
    [
        rect.x * scale,
        rect.y * scale,
        rect.width * scale,
        rect.height * scale,
    ]
}
