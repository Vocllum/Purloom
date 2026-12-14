use std::ops::Range;

use crate::{
    Backdrop, Color, Command, HighFreqOverlay, ImageFilter, ImageFit, OverlayScene, Point, Rect,
    RetainedLayer, Scene,
};

use super::atlas::GpuAtlas;
use super::ir::{
    color_to_array, rect_to_dev, AtlasQuadInstance, PathVertex, SdfQuadInstance,
    ATLAS_MODE_R8_GLYPH, ATLAS_MODE_R8_TILE, ATLAS_MODE_RGBA_LINEAR, ATLAS_MODE_RGBA_NEAREST,
    ATLAS_MODE_RGBA_TILE, SDF_KIND_BACKDROP, SDF_KIND_BRUSHED_METAL, SDF_KIND_CERAMIC_CAP,
    SDF_KIND_CIRCLE_ARC, SDF_KIND_CLIP_SAND, SDF_KIND_CLIP_SEAGLASS, SDF_KIND_FILL,
    SDF_KIND_INNER_SHADOW, SDF_KIND_LINE, SDF_KIND_OUTER_SHADOW,
};
use super::tess::{PathTessellator, TessClip};

const MAX_BLUR_RADIUS_PX: f32 = 64.0;
pub(crate) const MAX_BLUR_OPS_PER_FRAME: usize = 8;

#[derive(Clone, Debug)]
pub enum GpuOp {
    SdfQuads {
        range: Range<u32>,
        scissor: [u32; 4],
    },
    AtlasQuads {
        range: Range<u32>,
        scissor: [u32; 4],
        backdrop_slot: Option<usize>,
    },
    Paths {
        range: Range<u32>,
        scissor: [u32; 4],
    },
    BackdropBlur {
        region: [f32; 4],
        clip_rect: [f32; 4],
        clip_radius: f32,
        radius_px: f32,
        scissor: [u32; 4],
    },
}

#[derive(Clone, Copy, Debug)]
struct ClipEntry {
    scissor: [u32; 4],
    rounded_rect: [f32; 4],
    rounded_radius: f32,
}

#[derive(Default)]
pub struct EncodedPass {
    pub sdf_quads: Vec<SdfQuadInstance>,
    pub atlas_quads: Vec<AtlasQuadInstance>,
    pub path_verts: Vec<PathVertex>,
    pub ops: Vec<GpuOp>,
    pub blur_count: usize,
    pub has_backdrop: bool,
}

impl EncodedPass {
    pub(super) fn can_cache_tide_foreground(&self, width: u32, height: u32) -> bool {
        if !self.has_backdrop || self.blur_count != 0 || self.ops.len() < 4 {
            return false;
        }
        let Some(GpuOp::SdfQuads { range, scissor }) = self.ops.first() else {
            return false;
        };
        let Some((first, rest)) = self.sdf_quads.split_first() else {
            return false;
        };
        range.start == 0
            && *scissor == [0, 0, width, height]
            && first.params[3] == SDF_KIND_BACKDROP
            && first.aux[1] == 3.0
            && first.shape_rect == [0.0, 0.0, width as f32, height as f32]
            && first.radii == [0.0; 4]
            && first.clip_rect == [0.0; 4]
            && !rest.iter().any(|quad| quad.params[3] == SDF_KIND_BACKDROP)
    }

    pub fn clear(&mut self) {
        self.sdf_quads.clear();
        self.atlas_quads.clear();
        self.path_verts.clear();
        self.ops.clear();
        self.blur_count = 0;
        self.has_backdrop = false;
    }

    fn push_sdf(&mut self, inst: SdfQuadInstance, scissor: [u32; 4]) {
        if scissor[2] == 0 || scissor[3] == 0 {
            return;
        }
        let idx = self.sdf_quads.len() as u32;
        self.sdf_quads.push(inst);
        if let Some(GpuOp::SdfQuads {
            range,
            scissor: prev_sc,
        }) = self.ops.last_mut()
        {
            if *prev_sc == scissor && range.end == idx {
                range.end = idx + 1;
                return;
            }
        }
        self.ops.push(GpuOp::SdfQuads {
            range: idx..(idx + 1),
            scissor,
        });
    }

    fn push_atlas(
        &mut self,
        inst: AtlasQuadInstance,
        scissor: [u32; 4],
        backdrop_slot: Option<usize>,
    ) {
        if scissor[2] == 0 || scissor[3] == 0 {
            return;
        }
        let idx = self.atlas_quads.len() as u32;
        self.atlas_quads.push(inst);
        if let Some(GpuOp::AtlasQuads {
            range,
            scissor: prev_sc,
            backdrop_slot: prev_slot,
        }) = self.ops.last_mut()
        {
            if *prev_sc == scissor && *prev_slot == backdrop_slot && range.end == idx {
                range.end = idx + 1;
                return;
            }
        }
        self.ops.push(GpuOp::AtlasQuads {
            range: idx..(idx + 1),
            scissor,
            backdrop_slot,
        });
    }

    fn record_path_range(&mut self, start: u32, end: u32, scissor: [u32; 4]) {
        if end <= start || scissor[2] == 0 || scissor[3] == 0 {
            return;
        }
        if let Some(GpuOp::Paths {
            range,
            scissor: prev_sc,
        }) = self.ops.last_mut()
        {
            if *prev_sc == scissor && range.end == start {
                range.end = end;
                return;
            }
        }
        self.ops.push(GpuOp::Paths {
            range: start..end,
            scissor,
        });
    }
}

pub struct SceneEncoder<'a> {
    viewport: (u32, u32),
    scale: f32,
    backdrop_blur_enabled: bool,
    clips: Vec<ClipEntry>,
    clip_floor: usize,
    opacity_stack: Vec<f32>,
    opacity_floor: usize,
    current_opacity: f32,
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    atlas: &'a mut GpuAtlas,
    tess: &'a mut PathTessellator,
    out: &'a mut EncodedPass,
}

impl<'a> SceneEncoder<'a> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        viewport: (u32, u32),
        scale: f32,
        backdrop_blur_enabled: bool,
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        atlas: &'a mut GpuAtlas,
        tess: &'a mut PathTessellator,
        out: &'a mut EncodedPass,
    ) -> Self {
        Self {
            viewport,
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
            backdrop_blur_enabled,
            clips: Vec::new(),
            clip_floor: 0,
            opacity_stack: Vec::new(),
            opacity_floor: 0,
            current_opacity: 1.0,
            device,
            queue,
            atlas,
            tess,
            out,
        }
    }

    fn encode_scoped(&mut self, commands: &[Command]) {
        let prev_clip_floor = self.clip_floor;
        let prev_opacity_floor = self.opacity_floor;
        let saved_clips = self.clips.len();
        let saved_ops = self.opacity_stack.len();
        let saved_opacity = self.current_opacity;

        self.clip_floor = saved_clips;
        self.opacity_floor = saved_ops;
        self.encode_commands(commands);

        self.clips.truncate(saved_clips);
        self.opacity_stack.truncate(saved_ops);
        self.current_opacity = saved_opacity;
        self.clip_floor = prev_clip_floor;
        self.opacity_floor = prev_opacity_floor;
    }

    pub fn encode_static(&mut self, base: &Scene, layers: &[RetainedLayer]) {
        self.encode_scoped(base.commands());

        for layer in layers {
            if layer.bounds.is_empty() {
                continue;
            }
            let saved_clips = self.clips.len();
            let saved_ops = self.opacity_stack.len();
            let saved_opacity = self.current_opacity;
            self.push_clip_rect(layer.bounds, 0.0);
            self.encode_scoped(&layer.commands);
            self.clips.truncate(saved_clips);
            self.opacity_stack.truncate(saved_ops);
            self.current_opacity = saved_opacity;
        }
    }

    pub fn encode_high_freq_overlay(&mut self, overlay: &HighFreqOverlay, playhead_color: Color) {
        let cmds = overlay.to_commands(playhead_color);
        self.encode_scoped(&cmds);
    }

    pub fn encode_overlay_scene(&mut self, overlay: &OverlayScene) {
        for &(rect, color) in &overlay.meter_bars {
            self.encode_rect(rect, 0.0, color);
        }
        for &(rect, color) in &overlay.playheads {
            self.encode_rect(rect, 0.0, color);
        }
        self.encode_scoped(&overlay.commands);
    }

    fn current_scissor(&self) -> [u32; 4] {
        self.clips
            .last()
            .map_or([0, 0, self.viewport.0, self.viewport.1], |c| c.scissor)
    }

    fn current_rounded_clip(&self) -> ([f32; 4], f32) {
        self.clips
            .last()
            .map_or(([0.0; 4], 0.0), |c| (c.rounded_rect, c.rounded_radius))
    }

    fn apply_opacity(&self, color: Color) -> Color {
        if self.current_opacity >= 0.999 {
            color
        } else {
            color.with_alpha((color.a * self.current_opacity).clamp(0.0, 1.0))
        }
    }

    fn push_clip_rect(&mut self, rect: Rect, radius: f32) {
        let dev = rect_to_dev(rect, self.scale);
        let x0 = dev[0].floor().max(0.0) as u32;
        let y0 = dev[1].floor().max(0.0) as u32;
        let x1 = (dev[0] + dev[2]).ceil().clamp(0.0, self.viewport.0 as f32) as u32;
        let y1 = (dev[1] + dev[3]).ceil().clamp(0.0, self.viewport.1 as f32) as u32;
        let new_sc = if x1 > x0 && y1 > y0 {
            [x0, y0, x1 - x0, y1 - y0]
        } else {
            [0, 0, 0, 0]
        };
        let parent_sc = self.current_scissor();
        let scissor = intersect_scissor(parent_sc, new_sc);
        let r_px = if radius.is_finite() && radius > 0.0 {
            radius * self.scale
        } else {
            0.0
        };
        let (rounded_rect, rounded_radius) = if r_px > 0.0 {
            (dev, r_px)
        } else if let Some(prev) = self.clips.last() {
            (prev.rounded_rect, prev.rounded_radius)
        } else {
            ([0.0; 4], 0.0)
        };
        self.clips.push(ClipEntry {
            scissor,
            rounded_rect,
            rounded_radius,
        });
    }

    fn pop_clip(&mut self) {
        if self.clips.len() > self.clip_floor {
            self.clips.pop();
        }
    }

    fn pop_layer(&mut self) {
        if self.opacity_stack.len() > self.opacity_floor {
            if let Some(prev) = self.opacity_stack.pop() {
                self.current_opacity = prev;
            }
        }
    }

    fn encode_commands(&mut self, commands: &[Command]) {
        for cmd in commands {
            self.encode_command(cmd);
        }
    }

    fn encode_command(&mut self, cmd: &Command) {
        match cmd {
            Command::PushClip(rect) => {
                self.push_clip_rect(*rect, 0.0);
                return;
            }
            Command::PushRoundedClip { rect, radius } => {
                self.push_clip_rect(*rect, *radius);
                return;
            }
            Command::PopClip => {
                self.pop_clip();
                return;
            }
            Command::PushLayer {
                bounds,
                opacity,
                backdrop,
            } => {
                let op = if opacity.is_finite() {
                    opacity.clamp(0.0, 1.0)
                } else {
                    1.0
                };
                self.opacity_stack.push(self.current_opacity);
                self.current_opacity *= op;
                if self.backdrop_blur_enabled
                    && self.current_opacity > 0.001
                    && self.out.blur_count < MAX_BLUR_OPS_PER_FRAME
                {
                    if let Some(Backdrop::Blur { radius }) = backdrop {
                        let r_px = (radius.max(0.0) * self.scale).min(MAX_BLUR_RADIUS_PX);
                        let cmd_scissor = self.current_scissor();
                        if r_px >= 0.5
                            && !bounds.is_empty()
                            && cmd_scissor[2] > 0
                            && cmd_scissor[3] > 0
                        {
                            let region = rect_to_dev(*bounds, self.scale);
                            let region_sc = dev_rect_to_scissor(region, self.viewport);
                            let scissor = intersect_scissor(cmd_scissor, region_sc);
                            if scissor[2] > 0 && scissor[3] > 0 {
                                let (clip_rect, clip_radius) = self.current_rounded_clip();
                                self.out.ops.push(GpuOp::BackdropBlur {
                                    region,
                                    clip_rect,
                                    clip_radius,
                                    radius_px: r_px,
                                    scissor,
                                });
                                self.out.blur_count += 1;
                            }
                        }
                    }
                }
                return;
            }
            Command::PopLayer => {
                self.pop_layer();
                return;
            }
            _ => {}
        }

        if self.current_opacity <= 0.001 {
            return;
        }
        let scissor = self.current_scissor();
        if scissor[2] == 0 || scissor[3] == 0 {
            return;
        }

        match cmd {
            Command::Rect {
                rect,
                radius,
                color,
            } => self.encode_rect(*rect, *radius, *color),
            Command::RoundedRect {
                rect,
                radii,
                fill,
                border_width,
                border_color,
            } => self.encode_rounded_rect(*rect, *radii, *fill, *border_width, *border_color),
            Command::Outline {
                rect,
                radius,
                width,
                color,
            } => self.encode_outline(*rect, *radius, *width, *color),
            Command::Gradient {
                rect,
                radius,
                top,
                bottom,
            } => self.encode_gradient(
                *rect,
                *radius,
                Point::new(rect.x, rect.y),
                Point::new(rect.x, rect.y + rect.height),
                *top,
                *bottom,
            ),
            Command::LinearGradient {
                rect,
                radius,
                from,
                to,
                stops,
            } => self.encode_linear_gradient(*rect, *radius, *from, *to, stops),
            Command::Shadow {
                rect,
                radius,
                blur,
                spread,
                offset,
                color,
            } => self.encode_outer_shadow(*rect, *radius, *blur, *spread, *offset, *color),
            Command::InnerShadow {
                rect,
                radius,
                blur,
                spread,
                offset,
                color,
            } => self.encode_inner_shadow(*rect, *radius, *blur, *spread, *offset, *color),
            Command::Circle {
                center,
                radius,
                color,
            } => self.encode_circle(*center, *radius, *color),
            Command::Arc {
                center,
                radius,
                start,
                sweep,
                width,
                color,
            } => self.encode_arc(*center, *radius, *start, *sweep, *width, *color),
            Command::BackdropShader {
                rect,
                radius,
                variant,
                time_sec,
                primary,
                secondary,
            } => self
                .encode_backdrop_shader(*rect, *radius, *variant, *time_sec, *primary, *secondary),
            Command::BrushedMetal {
                rect,
                radius,
                base,
                tint,
                chamfer_light,
                chamfer_shade,
                grain_strength,
            } => self.encode_brushed_metal(
                *rect,
                *radius,
                *base,
                *tint,
                *chamfer_light,
                *chamfer_shade,
                *grain_strength,
            ),
            Command::CeramicCap {
                rect,
                radii,
                base,
                highlight,
                rim_light,
                rim_shade,
                gloss,
                warmth,
            } => self.encode_ceramic_cap(
                *rect, *radii, *base, *highlight, *rim_light, *rim_shade, *gloss, *warmth,
            ),
            Command::ClipSandHeader {
                rect,
                radii,
                base_sand,
                track_color,
                grain_strength,
                shoreline_foam,
            } => self.encode_clip_sand_header(
                *rect,
                *radii,
                *base_sand,
                *track_color,
                *grain_strength,
                *shoreline_foam,
            ),
            Command::ClipSeaGlassBody {
                rect,
                radii,
                track_color,
                glass_tint,
                body_opacity,
                rim_alpha,
            } => self.encode_clip_seaglass_body(
                *rect,
                *radii,
                *track_color,
                *glass_tint,
                *body_opacity,
                *rim_alpha,
            ),
            Command::Mask { x, y, mask, color } => {
                let c = self.apply_opacity(*color);
                if c.a <= 0.001 {
                    return;
                }
                if let Some(uv_rect) = self.atlas.resolve_mask(self.queue, mask) {
                    let (clip_rect, clip_radius) = self.current_rounded_clip();
                    self.out.push_atlas(
                        AtlasQuadInstance {
                            bounds: [
                                *x as f32,
                                *y as f32,
                                mask.width() as f32,
                                mask.height() as f32,
                            ],
                            uv_rect,
                            clip_rect,
                            params: [clip_radius, ATLAS_MODE_R8_GLYPH, 0.0, 0.0],
                            color: color_to_array(c),
                        },
                        scissor,
                        None,
                    );
                }
            }
            Command::Tile { rect, mask, color } => {
                let c = self.apply_opacity(*color);
                if c.a <= 0.001 || rect.is_empty() {
                    return;
                }
                if let Some(uv_rect) = self.atlas.resolve_mask(self.queue, mask) {
                    let (clip_rect, clip_radius) = self.current_rounded_clip();
                    self.out.push_atlas(
                        AtlasQuadInstance {
                            bounds: rect_to_dev(*rect, self.scale),
                            uv_rect,
                            clip_rect,
                            params: [
                                clip_radius,
                                ATLAS_MODE_R8_TILE,
                                mask.width() as f32,
                                mask.height() as f32,
                            ],
                            color: color_to_array(c),
                        },
                        scissor,
                        None,
                    );
                }
            }
            Command::Image {
                rect,
                image,
                filter,
            } => {
                if rect.is_empty() {
                    return;
                }
                let mode = match filter {
                    ImageFilter::Bilinear => ATLAS_MODE_RGBA_LINEAR,
                    ImageFilter::Nearest => ATLAS_MODE_RGBA_NEAREST,
                };
                if GpuAtlas::should_use_dedicated_backdrop(image, false) {
                    if let Some(slot) =
                        self.atlas
                            .resolve_backdrop_texture(self.device, self.queue, image, false)
                    {
                        let (clip_rect, clip_radius) = self.current_rounded_clip();
                        self.out.push_atlas(
                            AtlasQuadInstance {
                                bounds: rect_to_dev(*rect, self.scale),
                                uv_rect: [0.0, 0.0, 1.0, 1.0],
                                clip_rect,
                                params: [clip_radius, mode, 0.0, 0.0],
                                color: [1.0, 1.0, 1.0, self.current_opacity],
                            },
                            scissor,
                            Some(slot),
                        );
                    }
                } else if let Some(uv_rect) = self.atlas.resolve_bitmap(self.queue, image) {
                    let (clip_rect, clip_radius) = self.current_rounded_clip();
                    self.out.push_atlas(
                        AtlasQuadInstance {
                            bounds: rect_to_dev(*rect, self.scale),
                            uv_rect,
                            clip_rect,
                            params: [clip_radius, mode, 0.0, 0.0],
                            color: [1.0, 1.0, 1.0, self.current_opacity],
                        },
                        scissor,
                        None,
                    );
                }
            }
            Command::ImageStyled {
                rect,
                image,
                fit,
                radii,
                tint,
            } => {
                self.encode_image_styled(*rect, image, *fit, *radii, *tint, scissor);
            }
            Command::Line {
                from,
                to,
                width,
                color,
            } => {
                let c = self.apply_opacity(*color);
                let w = width * self.scale;
                if c.a <= 0.001 || !w.is_finite() || w <= 0.0 {
                    return;
                }
                let x0 = from.x * self.scale;
                let y0 = from.y * self.scale;
                let x1 = to.x * self.scale;
                let y1 = to.y * self.scale;
                if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
                    return;
                }
                let pad = w * 0.5 + 1.5;
                let min_x = x0.min(x1) - pad;
                let min_y = y0.min(y1) - pad;
                let max_x = x0.max(x1) + pad;
                let max_y = y0.max(y1) + pad;
                let (clip_rect, clip_radius) = self.current_rounded_clip();
                self.out.push_sdf(
                    SdfQuadInstance {
                        bounds: [min_x, min_y, max_x - min_x, max_y - min_y],
                        shape_rect: [min_x, min_y, max_x - min_x, max_y - min_y],
                        radii: [0.0; 4],
                        clip_rect,
                        params: [clip_radius, w, 0.0, SDF_KIND_LINE],
                        color_a: color_to_array(c),
                        color_b: [0.0; 4],
                        aux: [x0, y0, x1, y1],
                    },
                    scissor,
                );
            }
            Command::Polygon { points, color } => {
                let c = self.apply_opacity(*color);
                if c.a <= 0.001 {
                    return;
                }
                let (clip_rect, clip_radius) = self.current_rounded_clip();
                let clip = TessClip {
                    rect: clip_rect,
                    radius: clip_radius,
                };
                let start = self.out.path_verts.len() as u32;
                self.tess
                    .tessellate_polygon(points, c, self.scale, clip, &mut self.out.path_verts);
                let end = self.out.path_verts.len() as u32;
                self.out.record_path_range(start, end, scissor);
            }
            Command::Ribbon { points, color } => {
                let c = self.apply_opacity(*color);
                if c.a <= 0.001 {
                    return;
                }
                let (clip_rect, clip_radius) = self.current_rounded_clip();
                let clip = TessClip {
                    rect: clip_rect,
                    radius: clip_radius,
                };
                let start = self.out.path_verts.len() as u32;
                self.tess
                    .tessellate_ribbon(points, c, self.scale, clip, &mut self.out.path_verts);
                let end = self.out.path_verts.len() as u32;
                self.out.record_path_range(start, end, scissor);
            }
            Command::Path { path, fill, stroke } => {
                let fill_op = fill.map(|c| self.apply_opacity(c));
                let stroke_op = stroke.as_ref().map(|s| {
                    let mut copy = s.clone();
                    copy.color = self.apply_opacity(copy.color);
                    copy
                });
                let (clip_rect, clip_radius) = self.current_rounded_clip();
                let clip = TessClip {
                    rect: clip_rect,
                    radius: clip_radius,
                };
                let start = self.out.path_verts.len() as u32;
                self.tess.tessellate_path(
                    path,
                    fill_op,
                    stroke_op.as_ref(),
                    self.scale,
                    clip,
                    &mut self.out.path_verts,
                );
                let end = self.out.path_verts.len() as u32;
                self.out.record_path_range(start, end, scissor);
            }
            Command::PushClip(_)
            | Command::PushRoundedClip { .. }
            | Command::PopClip
            | Command::PushLayer { .. }
            | Command::PopLayer => {}
        }
    }

    fn encode_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        let c = self.apply_opacity(color);
        if rect.is_empty() || c.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r = radius.max(0.0) * self.scale;
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: [r; 4],
                clip_rect,
                params: [clip_radius, 0.0, 0.0, SDF_KIND_FILL],
                color_a: color_to_array(c),
                color_b: [0.0; 4],
                aux: [0.0; 4],
            },
            self.current_scissor(),
        );
    }

    fn encode_rounded_rect(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        fill: Color,
        border_width: f32,
        border_color: Color,
    ) {
        let f = self.apply_opacity(fill);
        let b = self.apply_opacity(border_color);
        if rect.is_empty() || (f.a <= 0.001 && (border_width <= 0.0 || b.a <= 0.001)) {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r4 = [
            radii[0].max(0.0) * self.scale,
            radii[1].max(0.0) * self.scale,
            radii[2].max(0.0) * self.scale,
            radii[3].max(0.0) * self.scale,
        ];
        let bw = border_width.max(0.0) * self.scale;
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: r4,
                clip_rect,
                params: [clip_radius, bw, 0.0, SDF_KIND_FILL],
                color_a: color_to_array(f),
                color_b: color_to_array(b),
                aux: [0.0; 4],
            },
            self.current_scissor(),
        );
    }

    fn encode_outline(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        let c = self.apply_opacity(color);
        if rect.is_empty() || width <= 0.0 || c.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r = radius.max(0.0) * self.scale;
        let bw = (width * self.scale).min(dev[2] * 0.5).min(dev[3] * 0.5);
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: [r; 4],
                clip_rect,
                params: [clip_radius, bw, 0.0, SDF_KIND_FILL],
                color_a: [0.0; 4],
                color_b: color_to_array(c),
                aux: [0.0; 4],
            },
            self.current_scissor(),
        );
    }

    fn encode_gradient(
        &mut self,
        rect: Rect,
        radius: f32,
        from: Point,
        to: Point,
        start: Color,
        end: Color,
    ) {
        let a = self.apply_opacity(start);
        let b = self.apply_opacity(end);
        if rect.is_empty() || (a.a <= 0.001 && b.a <= 0.001) {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r = radius.max(0.0) * self.scale;
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: [r; 4],
                clip_rect,
                params: [clip_radius, 0.0, 0.0, SDF_KIND_FILL],
                color_a: color_to_array(a),
                color_b: color_to_array(b),
                aux: [
                    from.x * self.scale,
                    from.y * self.scale,
                    to.x * self.scale,
                    to.y * self.scale,
                ],
            },
            self.current_scissor(),
        );
    }

    fn encode_linear_gradient(
        &mut self,
        rect: Rect,
        radius: f32,
        from: Point,
        to: Point,
        stops: &[(f32, Color)],
    ) {
        if rect.is_empty() || stops.is_empty() {
            return;
        }
        if stops.len() == 1 {
            self.encode_rect(rect, radius, stops[0].1);
            return;
        }
        // Two-stop fast path (covers 95%+ of UI gradients in a single instanced quad).
        let first = stops[0];
        let last = stops[stops.len() - 1];
        if stops.len() == 2 {
            let t0 = first.0.clamp(0.0, 1.0);
            let t1 = last.0.clamp(0.0, 1.0);
            let p0 = Point::new(from.x + (to.x - from.x) * t0, from.y + (to.y - from.y) * t0);
            let p1 = Point::new(from.x + (to.x - from.x) * t1, from.y + (to.y - from.y) * t1);
            self.encode_gradient(rect, radius, p0, p1, first.1, last.1);
            return;
        }
        // Multi-stop fallback: clip to rounded rect and emit per-segment gradients along the dominant axis.
        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let vertical = dy.abs() >= dx.abs();
        self.push_clip_rect(rect, radius);
        for seg in stops.windows(2) {
            let (t0, c0) = seg[0];
            let (t1, c1) = seg[1];
            let t0 = t0.clamp(0.0, 1.0);
            let t1 = t1.clamp(0.0, 1.0);
            if t1 <= t0 {
                continue;
            }
            let p0 = Point::new(from.x + dx * t0, from.y + dy * t0);
            let p1 = Point::new(from.x + dx * t1, from.y + dy * t1);
            let sub = if vertical {
                let y0 = p0.y.min(p1.y).max(rect.y);
                let y1 = p0.y.max(p1.y).min(rect.bottom());
                Rect::new(rect.x, y0, rect.width, (y1 - y0).max(0.0))
            } else {
                let x0 = p0.x.min(p1.x).max(rect.x);
                let x1 = p0.x.max(p1.x).min(rect.right());
                Rect::new(x0, rect.y, (x1 - x0).max(0.0), rect.height)
            };
            self.encode_gradient(sub, 0.0, p0, p1, c0, c1);
        }
        self.pop_clip();
    }

    fn encode_outer_shadow(
        &mut self,
        rect: Rect,
        radius: f32,
        blur: f32,
        spread: f32,
        offset: Point,
        color: Color,
    ) {
        let c = self.apply_opacity(color);
        if rect.is_empty() || c.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let blur_px = blur.max(0.0) * self.scale;
        let spread_px = spread * self.scale;
        let ox = offset.x * self.scale;
        let oy = offset.y * self.scale;
        let blur_pad = blur_px * 1.6 + 1.5;
        let eff_half_x = (dev[2] * 0.5 + spread_px).max(0.5);
        let eff_half_y = (dev[3] * 0.5 + spread_px).max(0.5);
        let cx = dev[0] + dev[2] * 0.5 + ox;
        let cy = dev[1] + dev[3] * 0.5 + oy;
        let qhx = eff_half_x + blur_pad;
        let qhy = eff_half_y + blur_pad;
        let raw_bounds = [cx - qhx, cy - qhy, qhx * 2.0, qhy * 2.0];
        let scissor = self.current_scissor();
        let Some(bounds) = clamp_bounds_to_scissor(raw_bounds, scissor) else {
            return;
        };
        let r = radius.max(0.0) * self.scale;
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds,
                shape_rect: dev,
                radii: [r; 4],
                clip_rect,
                params: [clip_radius, 0.0, blur_px, SDF_KIND_OUTER_SHADOW],
                color_a: color_to_array(c),
                color_b: [0.0; 4],
                aux: [ox, oy, spread_px, 0.0],
            },
            scissor,
        );
    }

    fn encode_inner_shadow(
        &mut self,
        rect: Rect,
        radius: f32,
        blur: f32,
        spread: f32,
        offset: Point,
        color: Color,
    ) {
        let c = self.apply_opacity(color);
        if rect.is_empty() || c.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let blur_px = blur.max(0.0) * self.scale;
        let spread_px = spread * self.scale;
        let ox = offset.x * self.scale;
        let oy = offset.y * self.scale;
        let r = radius.max(0.0) * self.scale;
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        let scissor = self.current_scissor();
        let color_arr = color_to_array(c);
        let full_quad = expand_aa(dev, 1.0);

        // Compute guaranteed-zero safe interior to decompose large inner shadows/bevels into
        // 4 disjoint perimeter strips (same draw call), skipping 80-98% of shaded pixels at 4K.
        let sigma = blur_px * 0.5;
        let blur_m = if sigma < 0.35 { 1.0 } else { 3.5 * sigma + 1.5 };
        let inner_hx = (dev[2] * 0.5 - spread_px).max(0.5);
        let inner_hy = (dev[3] * 0.5 - spread_px).max(0.5);
        let inner_c = (r - spread_px).max(0.0).min(inner_hx).min(inner_hy);
        let corner_m = 0.3 * inner_c;

        let left_inset = (spread_px + ox + blur_m + corner_m).max(1.5);
        let right_inset = (spread_px - ox + blur_m + corner_m).max(1.5);
        let top_inset = (spread_px + oy + blur_m + corner_m).max(1.5);
        let bot_inset = (spread_px - oy + blur_m + corner_m).max(1.5);

        let ix0 = (dev[0] + left_inset).ceil();
        let iy0 = (dev[1] + top_inset).ceil();
        let ix1 = (dev[0] + dev[2] - right_inset).floor();
        let iy1 = (dev[1] + dev[3] - bot_inset).floor();

        if ix1 - ix0 >= 16.0 && iy1 - iy0 >= 16.0 {
            let qx0 = full_quad[0];
            let qy0 = full_quad[1];
            let qx1 = qx0 + full_quad[2];
            let qy1 = qy0 + full_quad[3];
            let strips = [
                [qx0, qy0, full_quad[2], (iy0 - qy0).max(0.0)],
                [qx0, iy1, full_quad[2], (qy1 - iy1).max(0.0)],
                [qx0, iy0, (ix0 - qx0).max(0.0), iy1 - iy0],
                [ix1, iy0, (qx1 - ix1).max(0.0), iy1 - iy0],
            ];
            for strip in strips {
                if let Some(clamped) = clamp_bounds_to_scissor(strip, scissor) {
                    self.out.push_sdf(
                        SdfQuadInstance {
                            bounds: clamped,
                            shape_rect: dev,
                            radii: [r; 4],
                            clip_rect,
                            params: [clip_radius, 0.0, blur_px, SDF_KIND_INNER_SHADOW],
                            color_a: color_arr,
                            color_b: [0.0; 4],
                            aux: [ox, oy, spread_px, 0.0],
                        },
                        scissor,
                    );
                }
            }
            return;
        }

        if let Some(clamped) = clamp_bounds_to_scissor(full_quad, scissor) {
            self.out.push_sdf(
                SdfQuadInstance {
                    bounds: clamped,
                    shape_rect: dev,
                    radii: [r; 4],
                    clip_rect,
                    params: [clip_radius, 0.0, blur_px, SDF_KIND_INNER_SHADOW],
                    color_a: color_arr,
                    color_b: [0.0; 4],
                    aux: [ox, oy, spread_px, 0.0],
                },
                scissor,
            );
        }
    }

    fn encode_circle(&mut self, center: Point, radius: f32, color: Color) {
        let c = self.apply_opacity(color);
        if radius <= 0.0 || c.a <= 0.001 {
            return;
        }
        let cx = center.x * self.scale;
        let cy = center.y * self.scale;
        let r = radius * self.scale;
        let shape = [cx - r, cy - r, r * 2.0, r * 2.0];
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(shape, 1.5),
                shape_rect: shape,
                radii: [r; 4],
                clip_rect,
                params: [clip_radius, 0.0, 0.0, SDF_KIND_CIRCLE_ARC],
                color_a: color_to_array(c),
                color_b: [0.0; 4],
                aux: [0.0; 4],
            },
            self.current_scissor(),
        );
    }

    fn encode_arc(
        &mut self,
        center: Point,
        radius: f32,
        start: f32,
        sweep: f32,
        width: f32,
        color: Color,
    ) {
        let c = self.apply_opacity(color);
        if radius <= 0.0 || width <= 0.0 || sweep == 0.0 || c.a <= 0.001 {
            return;
        }
        let cx = center.x * self.scale;
        let cy = center.y * self.scale;
        let r = radius * self.scale;
        let w = width * self.scale;
        let outer = r + w * 0.5;
        let shape = [cx - outer, cy - outer, outer * 2.0, outer * 2.0];
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(shape, 1.5),
                shape_rect: shape,
                radii: [r, r, r, r],
                clip_rect,
                params: [clip_radius, w, 0.0, SDF_KIND_CIRCLE_ARC],
                color_a: color_to_array(c),
                color_b: [0.0; 4],
                aux: [start, sweep, 0.0, 0.0],
            },
            self.current_scissor(),
        );
    }

    fn encode_backdrop_shader(
        &mut self,
        rect: Rect,
        radius: f32,
        variant: u32,
        time_sec: f32,
        primary: Color,
        secondary: Color,
    ) {
        let a = self.apply_opacity(primary);
        let b = self.apply_opacity(secondary);
        if rect.is_empty() || a.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r = radius.max(0.0) * self.scale;
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        self.out.has_backdrop = true;
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: [r; 4],
                clip_rect,
                params: [clip_radius, 0.0, 0.0, SDF_KIND_BACKDROP],
                color_a: color_to_array(a),
                color_b: color_to_array(b),
                aux: [time_sec, variant as f32, 0.0, 0.0],
            },
            self.current_scissor(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_brushed_metal(
        &mut self,
        rect: Rect,
        radius: [f32; 4],
        base: Color,
        tint: Color,
        chamfer_light: Color,
        chamfer_shade: Color,
        grain_strength: f32,
    ) {
        let b_col = self.apply_opacity(base);
        if rect.is_empty() || !b_col.a.is_finite() || b_col.a <= 0.001 {
            return;
        }
        let t_col = tint;
        let cl = chamfer_light;
        let cs = chamfer_shade;
        let dev = rect_to_dev(rect, self.scale);
        let r4 = [
            radius[0].max(0.0) * self.scale,
            radius[1].max(0.0) * self.scale,
            radius[2].max(0.0) * self.scale,
            radius[3].max(0.0) * self.scale,
        ];
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        let cl_packed = pack_color_2x16(cl);
        let cs_packed = pack_color_2x16(cs);
        let gs = if grain_strength.is_finite() {
            grain_strength.clamp(0.0, 2.0)
        } else {
            0.0
        };
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: r4,
                clip_rect,
                params: [clip_radius, gs, self.scale, SDF_KIND_BRUSHED_METAL],
                color_a: color_to_array(b_col),
                color_b: color_to_array(t_col),
                aux: [cl_packed[0], cl_packed[1], cs_packed[0], cs_packed[1]],
            },
            self.current_scissor(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_ceramic_cap(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        base: Color,
        highlight: Color,
        rim_light: Color,
        rim_shade: Color,
        gloss: f32,
        warmth: f32,
    ) {
        let b_col = self.apply_opacity(base);
        if rect.is_empty() || !b_col.a.is_finite() || b_col.a <= 0.001 {
            return;
        }
        let hi_col = crate::scene::apply_ceramic_warmth(highlight, warmth);
        let dev = rect_to_dev(rect, self.scale);
        let r4 = [
            radii[0].max(0.0) * self.scale,
            radii[1].max(0.0) * self.scale,
            radii[2].max(0.0) * self.scale,
            radii[3].max(0.0) * self.scale,
        ];
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        let rl_packed = pack_color_2x16(rim_light);
        let rs_packed = pack_color_2x16(rim_shade);
        let gloss_val = if gloss.is_finite() {
            gloss.clamp(1.0, 64.0)
        } else {
            18.0
        };
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: r4,
                clip_rect,
                params: [clip_radius, gloss_val, self.scale, SDF_KIND_CERAMIC_CAP],
                color_a: color_to_array(b_col),
                color_b: color_to_array(hi_col),
                aux: [rl_packed[0], rl_packed[1], rs_packed[0], rs_packed[1]],
            },
            self.current_scissor(),
        );
    }

    fn encode_image_styled(
        &mut self,
        rect: Rect,
        image: &std::sync::Arc<crate::Bitmap>,
        fit: ImageFit,
        radii: [f32; 4],
        tint: Color,
        scissor: [u32; 4],
    ) {
        let effective_tint = self.apply_opacity(tint);
        if rect.is_empty() || effective_tint.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        if dev[2] <= 0.0 || dev[3] <= 0.0 {
            return;
        }
        let img_w = image.width().max(1) as f32;
        let img_h = image.height().max(1) as f32;
        let is_tile = matches!(fit, ImageFit::Tile { .. });

        let (draw_bounds, sub_uv, mode, tile_w, tile_h) = match fit {
            ImageFit::Stretch => (dev, [0.0, 0.0, 1.0, 1.0], ATLAS_MODE_RGBA_LINEAR, 0.0, 0.0),
            ImageFit::Contain => {
                let s = (dev[2] / img_w).min(dev[3] / img_h);
                let dw = (img_w * s).max(1.0);
                let dh = (img_h * s).max(1.0);
                let dx = dev[0] + (dev[2] - dw) * 0.5;
                let dy = dev[1] + (dev[3] - dh) * 0.5;
                (
                    [dx, dy, dw, dh],
                    [0.0, 0.0, 1.0, 1.0],
                    ATLAS_MODE_RGBA_LINEAR,
                    0.0,
                    0.0,
                )
            }
            ImageFit::Cover => {
                let img_aspect = img_w / img_h;
                let rect_aspect = dev[2] / dev[3];
                let sub = if img_aspect > rect_aspect {
                    let uw = (rect_aspect / img_aspect).clamp(0.001, 1.0);
                    [(1.0 - uw) * 0.5, 0.0, uw, 1.0]
                } else {
                    let vh = (img_aspect / rect_aspect).clamp(0.001, 1.0);
                    [0.0, (1.0 - vh) * 0.5, 1.0, vh]
                };
                (dev, sub, ATLAS_MODE_RGBA_LINEAR, 0.0, 0.0)
            }
            ImageFit::Tile { tile_w, tile_h } => {
                let tw = (if tile_w.is_finite() && tile_w > 0.0 {
                    tile_w
                } else {
                    img_w
                }) * self.scale;
                let th = (if tile_h.is_finite() && tile_h > 0.0 {
                    tile_h
                } else {
                    img_h
                }) * self.scale;
                (
                    dev,
                    [0.0, 0.0, 1.0, 1.0],
                    ATLAS_MODE_RGBA_TILE,
                    tw.max(1.0),
                    th.max(1.0),
                )
            }
        };

        let (base_clip_rect, base_clip_radius) = self.current_rounded_clip();
        let max_r = radii
            .iter()
            .copied()
            .filter(|r| r.is_finite() && *r > 0.0)
            .fold(0.0_f32, f32::max)
            * self.scale;
        let (clip_rect, clip_radius) = if base_clip_radius <= 0.0 && max_r > 0.0 {
            (dev, max_r)
        } else {
            (base_clip_rect, base_clip_radius)
        };

        let use_dedicated = GpuAtlas::should_use_dedicated_backdrop(image, is_tile);
        let (uv_rect, backdrop_slot) = if use_dedicated {
            let Some(slot) =
                self.atlas
                    .resolve_backdrop_texture(self.device, self.queue, image, is_tile)
            else {
                return;
            };
            (sub_uv, Some(slot))
        } else {
            let Some(atlas_uv) = self.atlas.resolve_bitmap(self.queue, image) else {
                return;
            };
            let mapped = [
                atlas_uv[0] + sub_uv[0] * atlas_uv[2],
                atlas_uv[1] + sub_uv[1] * atlas_uv[3],
                sub_uv[2] * atlas_uv[2],
                sub_uv[3] * atlas_uv[3],
            ];
            (mapped, None)
        };

        self.out.push_atlas(
            AtlasQuadInstance {
                bounds: draw_bounds,
                uv_rect,
                clip_rect,
                params: [clip_radius, mode, tile_w, tile_h],
                color: color_to_array(effective_tint),
            },
            scissor,
            backdrop_slot,
        );
    }

    fn encode_clip_sand_header(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        base_sand: Color,
        track_color: Color,
        grain_strength: f32,
        shoreline_foam: f32,
    ) {
        let sand_col = self.apply_opacity(base_sand);
        if rect.is_empty() || !sand_col.a.is_finite() || sand_col.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r4 = [
            radii[0].max(0.0) * self.scale,
            radii[1].max(0.0) * self.scale,
            radii[2].max(0.0) * self.scale,
            radii[3].max(0.0) * self.scale,
        ];
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        let gs = if grain_strength.is_finite() {
            grain_strength.clamp(0.0, 2.0)
        } else {
            0.85
        };
        let foam = if shoreline_foam.is_finite() {
            shoreline_foam.clamp(0.0, 2.0)
        } else {
            0.85
        };
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: r4,
                clip_rect,
                params: [clip_radius, gs, foam, SDF_KIND_CLIP_SAND],
                color_a: color_to_array(sand_col),
                color_b: color_to_array(track_color),
                aux: [self.scale, 0.0, 0.0, 0.0],
            },
            self.current_scissor(),
        );
    }

    fn encode_clip_seaglass_body(
        &mut self,
        rect: Rect,
        radii: [f32; 4],
        track_color: Color,
        glass_tint: Color,
        body_opacity: f32,
        rim_alpha: f32,
    ) {
        let t_col = self.apply_opacity(track_color);
        if rect.is_empty() || !t_col.a.is_finite() || t_col.a <= 0.001 {
            return;
        }
        let dev = rect_to_dev(rect, self.scale);
        let r4 = [
            radii[0].max(0.0) * self.scale,
            radii[1].max(0.0) * self.scale,
            radii[2].max(0.0) * self.scale,
            radii[3].max(0.0) * self.scale,
        ];
        let (clip_rect, clip_radius) = self.current_rounded_clip();
        let op = if body_opacity.is_finite() {
            body_opacity.clamp(0.04, 0.75)
        } else {
            0.26
        };
        let rim = if rim_alpha.is_finite() {
            rim_alpha.clamp(0.0, 1.5)
        } else {
            0.85
        };
        self.out.push_sdf(
            SdfQuadInstance {
                bounds: expand_aa(dev, 1.0),
                shape_rect: dev,
                radii: r4,
                clip_rect,
                params: [clip_radius, op, rim, SDF_KIND_CLIP_SEAGLASS],
                color_a: color_to_array(t_col),
                color_b: color_to_array(glass_tint),
                aux: [self.scale, 0.0, 0.0, 0.0],
            },
            self.current_scissor(),
        );
    }
}

#[inline]
fn pack_color_2x16(c: Color) -> [f32; 2] {
    let norm = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let r = (norm(c.r) * 255.0).round() as u32;
    let g = (norm(c.g) * 255.0).round() as u32;
    let b = (norm(c.b) * 255.0).round() as u32;
    let a = (norm(c.a) * 255.0).round() as u32;
    [((r << 8) | g) as f32, ((b << 8) | a) as f32]
}

#[inline]
fn dev_rect_to_scissor(dev: [f32; 4], viewport: (u32, u32)) -> [u32; 4] {
    let x0 = dev[0].floor().max(0.0) as u32;
    let y0 = dev[1].floor().max(0.0) as u32;
    let x1 = (dev[0] + dev[2]).ceil().clamp(0.0, viewport.0 as f32) as u32;
    let y1 = (dev[1] + dev[3]).ceil().clamp(0.0, viewport.1 as f32) as u32;
    if x1 > x0 && y1 > y0 {
        [x0, y0, x1 - x0, y1 - y0]
    } else {
        [0, 0, 0, 0]
    }
}

#[inline]
fn clamp_bounds_to_scissor(bounds: [f32; 4], scissor: [u32; 4]) -> Option<[f32; 4]> {
    if scissor[2] == 0 || scissor[3] == 0 {
        return None;
    }
    let sx0 = scissor[0] as f32;
    let sy0 = scissor[1] as f32;
    let sx1 = (scissor[0].saturating_add(scissor[2])) as f32;
    let sy1 = (scissor[1].saturating_add(scissor[3])) as f32;
    let x0 = bounds[0].max(sx0);
    let y0 = bounds[1].max(sy0);
    let x1 = (bounds[0] + bounds[2]).min(sx1);
    let y1 = (bounds[1] + bounds[3]).min(sy1);
    if x1 > x0 && y1 > y0 {
        Some([x0, y0, x1 - x0, y1 - y0])
    } else {
        None
    }
}

#[inline]
fn expand_aa(rect: [f32; 4], pad: f32) -> [f32; 4] {
    [
        rect[0] - pad,
        rect[1] - pad,
        rect[2] + pad * 2.0,
        rect[3] + pad * 2.0,
    ]
}

#[inline]
fn intersect_scissor(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0].saturating_add(a[2])).min(b[0].saturating_add(b[2]));
    let y1 = (a[1].saturating_add(a[3])).min(b[1].saturating_add(b[3]));
    if x1 > x0 && y1 > y0 {
        [x0, y0, x1 - x0, y1 - y0]
    } else {
        [0, 0, 0, 0]
    }
}
