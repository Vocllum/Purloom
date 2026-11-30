use lyon_tessellation::math::point;
use lyon_tessellation::path::Path;
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, FillVertex, LineCap, LineJoin, StrokeOptions,
    StrokeTessellator, StrokeVertex, VertexBuffers,
};

use crate::{
    Color, LineCapStyle, LineJoinStyle, PathData, PathVerb, Point, RibbonPoint, StrokeStyle,
};

use super::ir::{color_to_array, PathVertex};

/// Active rounded-clip context passed to path tessellation.
#[derive(Clone, Copy, Debug)]
pub struct TessClip {
    pub rect: [f32; 4],
    pub radius: f32,
}

/// Stateless CPU-side vector path tessellator feeding the GPU `PathVertex` stream.
pub struct PathTessellator {
    fill: FillTessellator,
    stroke: StrokeTessellator,
}

impl Default for PathTessellator {
    fn default() -> Self {
        Self::new()
    }
}

impl PathTessellator {
    pub fn new() -> Self {
        Self {
            fill: FillTessellator::new(),
            stroke: StrokeTessellator::new(),
        }
    }

    pub fn tessellate_polygon(
        &mut self,
        points: &[Point],
        color: Color,
        scale: f32,
        clip: TessClip,
        out_verts: &mut Vec<PathVertex>,
    ) {
        if points.len() < 3 {
            return;
        }
        let mut builder = Path::builder();
        let mut started = false;
        for &p in points {
            if !p.x.is_finite() || !p.y.is_finite() {
                continue;
            }
            let pt = point(p.x * scale, p.y * scale);
            if !started {
                builder.begin(pt);
                started = true;
            } else {
                builder.line_to(pt);
            }
        }
        if !started {
            return;
        }
        builder.end(true);
        let path = builder.build();
        self.emit_fill(&path, color, clip, out_verts);
    }

    pub fn tessellate_ribbon(
        &mut self,
        points: &[RibbonPoint],
        color: Color,
        scale: f32,
        clip: TessClip,
        out_verts: &mut Vec<PathVertex>,
    ) {
        if points.len() < 2 {
            return;
        }
        let col = color_to_array(color);
        for seg in points.windows(2) {
            let a = seg[0];
            let b = seg[1];
            let ax = a.at.x * scale;
            let ay = a.at.y * scale;
            let bx = b.at.x * scale;
            let by = b.at.y * scale;
            let dx = bx - ax;
            let dy = by - ay;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1e-4 {
                continue;
            }
            let nx = -dy / len;
            let ny = dx / len;
            let ha = (a.width * scale).max(0.5) * 0.5;
            let hb = (b.width * scale).max(0.5) * 0.5;
            push_quad_tris(
                [ax + nx * ha, ay + ny * ha],
                [bx + nx * hb, by + ny * hb],
                [bx - nx * hb, by - ny * hb],
                [ax - nx * ha, ay - ny * ha],
                col,
                clip,
                out_verts,
            );
        }
    }

    pub fn tessellate_path(
        &mut self,
        data: &PathData,
        fill: Option<Color>,
        stroke: Option<&StrokeStyle>,
        scale: f32,
        clip: TessClip,
        out_verts: &mut Vec<PathVertex>,
    ) {
        let Some(path) = build_lyon_path(data, scale) else {
            return;
        };
        if let Some(fill_color) = fill {
            if fill_color.a > 0.0 {
                self.emit_fill(&path, fill_color, clip, out_verts);
            }
        }
        if let Some(style) = stroke {
            let w = style.width * scale;
            if w.is_finite() && w > 0.0 && style.color.a > 0.0 {
                if let Some(dash) = style.dash.as_ref().filter(|d| d.len() >= 2) {
                    let dashed = build_dashed_path(&path, dash, scale);
                    self.emit_stroke(&dashed, style, scale, clip, out_verts);
                } else {
                    self.emit_stroke(&path, style, scale, clip, out_verts);
                }
            }
        }
    }

    fn emit_fill(
        &mut self,
        path: &Path,
        color: Color,
        clip: TessClip,
        out_verts: &mut Vec<PathVertex>,
    ) {
        let col = color_to_array(color);
        let mut buffers: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
        let result = self.fill.tessellate_path(
            path,
            &FillOptions::default().with_tolerance(0.25),
            &mut BuffersBuilder::new(&mut buffers, |v: FillVertex| {
                let p = v.position();
                [p.x, p.y]
            }),
        );
        if result.is_err() {
            return;
        }
        out_verts.reserve(buffers.indices.len());
        for &idx in &buffers.indices {
            if let Some(&pos) = buffers.vertices.get(idx as usize) {
                out_verts.push(PathVertex {
                    pos,
                    color: col,
                    clip_rect: clip.rect,
                    clip_radius: clip.radius,
                });
            }
        }
    }

    fn emit_stroke(
        &mut self,
        path: &Path,
        style: &StrokeStyle,
        scale: f32,
        clip: TessClip,
        out_verts: &mut Vec<PathVertex>,
    ) {
        let col = color_to_array(style.color);
        let cap = match style.cap {
            LineCapStyle::Butt => LineCap::Butt,
            LineCapStyle::Round => LineCap::Round,
            LineCapStyle::Square => LineCap::Square,
        };
        let join = match style.join {
            LineJoinStyle::Miter => LineJoin::Miter,
            LineJoinStyle::Round => LineJoin::Round,
            LineJoinStyle::Bevel => LineJoin::Bevel,
        };
        let options = StrokeOptions::default()
            .with_line_width((style.width * scale).max(0.5))
            .with_line_cap(cap)
            .with_line_join(join)
            .with_tolerance(0.25);
        let mut buffers: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
        let result = self.stroke.tessellate_path(
            path,
            &options,
            &mut BuffersBuilder::new(&mut buffers, |v: StrokeVertex| {
                let p = v.position();
                [p.x, p.y]
            }),
        );
        if result.is_err() {
            return;
        }
        out_verts.reserve(buffers.indices.len());
        for &idx in &buffers.indices {
            if let Some(&pos) = buffers.vertices.get(idx as usize) {
                out_verts.push(PathVertex {
                    pos,
                    color: col,
                    clip_rect: clip.rect,
                    clip_radius: clip.radius,
                });
            }
        }
    }
}

fn build_lyon_path(data: &PathData, scale: f32) -> Option<Path> {
    if data.is_empty() {
        return None;
    }
    let mut builder = Path::builder();
    let mut open = false;
    let mut has_any = false;
    for &verb in data.verbs() {
        match verb {
            PathVerb::MoveTo(p) => {
                if open {
                    builder.end(false);
                }
                builder.begin(point(p.x * scale, p.y * scale));
                open = true;
                has_any = true;
            }
            PathVerb::LineTo(p) => {
                if !open {
                    builder.begin(point(p.x * scale, p.y * scale));
                    open = true;
                    has_any = true;
                } else {
                    builder.line_to(point(p.x * scale, p.y * scale));
                }
            }
            PathVerb::QuadTo(c, p) => {
                if !open {
                    builder.begin(point(p.x * scale, p.y * scale));
                    open = true;
                    has_any = true;
                } else {
                    builder.quadratic_bezier_to(
                        point(c.x * scale, c.y * scale),
                        point(p.x * scale, p.y * scale),
                    );
                }
            }
            PathVerb::CubicTo(c1, c2, p) => {
                if !open {
                    builder.begin(point(p.x * scale, p.y * scale));
                    open = true;
                    has_any = true;
                } else {
                    builder.cubic_bezier_to(
                        point(c1.x * scale, c1.y * scale),
                        point(c2.x * scale, c2.y * scale),
                        point(p.x * scale, p.y * scale),
                    );
                }
            }
            PathVerb::Close => {
                if open {
                    builder.end(true);
                    open = false;
                }
            }
        }
    }
    if open {
        builder.end(false);
    }
    has_any.then(|| builder.build())
}

fn build_dashed_path(source: &Path, intervals: &[f32], scale: f32) -> Path {
    use lyon_tessellation::path::iterator::PathIterator;
    let clean: Vec<f32> = intervals.iter().map(|&v| (v * scale).max(0.5)).collect();
    if clean.len() < 2 {
        return source.clone();
    }
    let mut out = Path::builder();
    let mut dash_idx = 0usize;
    let mut dash_rem = clean[0];
    let mut drawing = true;
    for evt in source.iter().flattened(0.5) {
        if let lyon_tessellation::path::Event::Line { from, to } = evt {
            let dx = to.x - from.x;
            let dy = to.y - from.y;
            let seg_len = (dx * dx + dy * dy).sqrt();
            if seg_len < 1e-4 {
                continue;
            }
            let mut cursor = 0.0_f32;
            while cursor < seg_len {
                let step = dash_rem.min(seg_len - cursor);
                let t0 = cursor / seg_len;
                let t1 = (cursor + step) / seg_len;
                if drawing {
                    out.begin(point(from.x + dx * t0, from.y + dy * t0));
                    out.line_to(point(from.x + dx * t1, from.y + dy * t1));
                    out.end(false);
                }
                cursor += step;
                dash_rem -= step;
                if dash_rem <= 1e-4 {
                    dash_idx = (dash_idx + 1) % clean.len();
                    dash_rem = clean[dash_idx];
                    drawing = !drawing;
                }
            }
        }
    }
    out.build()
}

fn push_quad_tris(
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    p3: [f32; 2],
    color: [f32; 4],
    clip: TessClip,
    out: &mut Vec<PathVertex>,
) {
    let v = |pos| PathVertex {
        pos,
        color,
        clip_rect: clip.rect,
        clip_radius: clip.radius,
    };
    out.push(v(p0));
    out.push(v(p1));
    out.push(v(p2));
    out.push(v(p0));
    out.push(v(p2));
    out.push(v(p3));
}
