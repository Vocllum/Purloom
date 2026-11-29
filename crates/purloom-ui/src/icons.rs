use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, Scene, StrokeStyle,
};

use crate::Icon;

const VIEWBOX: f32 = 16.0;

fn map_pt(rect: Rect, x: f32, y: f32) -> Point {
    let scale = rect.width.min(rect.height) / VIEWBOX;
    let ox = rect.x + (rect.width - VIEWBOX * scale) * 0.5;
    let oy = rect.y + (rect.height - VIEWBOX * scale) * 0.5;
    Point::new(ox + x * scale, oy + y * scale)
}

fn round_stroke(rect: Rect, width_vb: f32, color: Color) -> StrokeStyle {
    let scale = rect.width.min(rect.height) / VIEWBOX;
    StrokeStyle {
        width: (width_vb * scale).max(1.1),
        cap: LineCapStyle::Round,
        join: LineJoinStyle::Round,
        dash: None,
        color,
    }
}

fn push_stroke(scene: &mut Scene, rect: Rect, path: PathData, width_vb: f32, color: Color) {
    scene.push(Command::Path {
        path: Arc::new(path),
        fill: None,
        stroke: Some(round_stroke(rect, width_vb, color)),
    });
}

fn push_fill(scene: &mut Scene, path: PathData, color: Color) {
    scene.push(Command::Path {
        path: Arc::new(path),
        fill: Some(color),
        stroke: None,
    });
}

fn polyline(rect: Rect, pts: &[(f32, f32)], close: bool) -> PathData {
    let mut path = PathData::new();
    if let Some(&(x0, y0)) = pts.first() {
        path.move_to(map_pt(rect, x0, y0));
        for &(x, y) in &pts[1..] {
            path.line_to(map_pt(rect, x, y));
        }
        if close {
            path.close();
        }
    }
    path
}

fn add_segment(path: &mut PathData, rect: Rect, a: (f32, f32), b: (f32, f32)) {
    path.move_to(map_pt(rect, a.0, a.1));
    path.line_to(map_pt(rect, b.0, b.1));
}

fn add_rounded_rect(path: &mut PathData, rect: Rect, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let r = r.min(w * 0.5).min(h * 0.5);
    let x1 = x + w;
    let y1 = y + h;
    path.move_to(map_pt(rect, x + r, y));
    path.line_to(map_pt(rect, x1 - r, y));
    path.quad_to(map_pt(rect, x1, y), map_pt(rect, x1, y + r));
    path.line_to(map_pt(rect, x1, y1 - r));
    path.quad_to(map_pt(rect, x1, y1), map_pt(rect, x1 - r, y1));
    path.line_to(map_pt(rect, x + r, y1));
    path.quad_to(map_pt(rect, x, y1), map_pt(rect, x, y1 - r));
    path.line_to(map_pt(rect, x, y + r));
    path.quad_to(map_pt(rect, x, y), map_pt(rect, x + r, y));
    path.close();
}

/// Renders a crisp, pixel-aligned vector icon inside `square` using `purloom-gfx` `PathData`.
/// Zero font-glyph fallbacks: guarantees `missing_glyphs() == 0` across all themes and platforms.
pub fn draw_icon(scene: &mut Scene, icon: Icon, square: Rect, color: Color) {
    if square.width <= 0.5 || square.height <= 0.5 {
        return;
    }
    let scale = square.width.min(square.height) / VIEWBOX;
    let stroke_w = 1.65;
    match icon {
        Icon::Play => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 4.4, 2.8));
            p.line_to(map_pt(square, 13.0, 8.0));
            p.line_to(map_pt(square, 4.4, 13.2));
            p.close();
            scene.push(Command::Path {
                path: Arc::new(p),
                fill: Some(color),
                stroke: Some(round_stroke(square, 1.0, color)),
            });
        }
        Icon::Stop => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 3.6, 3.6, 8.8, 8.8, 1.8);
            push_fill(scene, p, color);
        }
        Icon::Record => {
            scene.push(Command::Circle {
                center: map_pt(square, 8.0, 8.0),
                radius: (4.6 * scale).max(1.5),
                color,
            });
        }
        Icon::Plus => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (3.2, 8.0), (12.8, 8.0));
            add_segment(&mut p, square, (8.0, 3.2), (8.0, 12.8));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::Minus => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (3.2, 8.0), (12.8, 8.0));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::Close => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (4.0, 4.0), (12.0, 12.0));
            add_segment(&mut p, square, (12.0, 4.0), (4.0, 12.0));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::ArrowUp => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (8.0, 12.6), (8.0, 3.6));
            p.move_to(map_pt(square, 4.4, 7.0));
            p.line_to(map_pt(square, 8.0, 3.4));
            p.line_to(map_pt(square, 11.6, 7.0));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::ArrowDown => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (8.0, 3.4), (8.0, 12.4));
            p.move_to(map_pt(square, 4.4, 9.0));
            p.line_to(map_pt(square, 8.0, 12.6));
            p.line_to(map_pt(square, 11.6, 9.0));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::ArrowLeft => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (12.6, 8.0), (3.6, 8.0));
            p.move_to(map_pt(square, 7.0, 4.4));
            p.line_to(map_pt(square, 3.4, 8.0));
            p.line_to(map_pt(square, 7.0, 11.6));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::ArrowRight => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (3.4, 8.0), (12.4, 8.0));
            p.move_to(map_pt(square, 9.0, 4.4));
            p.line_to(map_pt(square, 12.6, 8.0));
            p.line_to(map_pt(square, 9.0, 11.6));
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::ChevronLeft => {
            let p = polyline(square, &[(10.2, 3.6), (5.8, 8.0), (10.2, 12.4)], false);
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::ChevronRight => {
            let p = polyline(square, &[(5.8, 3.6), (10.2, 8.0), (5.8, 12.4)], false);
            push_stroke(scene, square, p, stroke_w, color);
        }
        Icon::Loop => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 3.0, 7.4));
            p.line_to(map_pt(square, 3.0, 5.4));
            p.quad_to(map_pt(square, 3.0, 3.8), map_pt(square, 4.8, 3.8));
            p.line_to(map_pt(square, 12.4, 3.8));
            p.move_to(map_pt(square, 10.2, 1.9));
            p.line_to(map_pt(square, 12.6, 3.8));
            p.line_to(map_pt(square, 10.2, 5.7));

            p.move_to(map_pt(square, 13.0, 8.6));
            p.line_to(map_pt(square, 13.0, 10.6));
            p.quad_to(map_pt(square, 13.0, 12.2), map_pt(square, 11.2, 12.2));
            p.line_to(map_pt(square, 3.6, 12.2));
            p.move_to(map_pt(square, 5.8, 10.3));
            p.line_to(map_pt(square, 3.4, 12.2));
            p.line_to(map_pt(square, 5.8, 14.1));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::Undo => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 6.2, 3.4));
            p.line_to(map_pt(square, 3.0, 6.2));
            p.line_to(map_pt(square, 6.2, 9.0));
            p.move_to(map_pt(square, 3.4, 6.2));
            p.line_to(map_pt(square, 9.4, 6.2));
            p.cubic_to(
                map_pt(square, 13.2, 6.2),
                map_pt(square, 13.4, 12.2),
                map_pt(square, 9.0, 12.2),
            );
            p.line_to(map_pt(square, 5.4, 12.2));
            push_stroke(scene, square, p, 1.55, color);
        }
        Icon::Redo => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 9.8, 3.4));
            p.line_to(map_pt(square, 13.0, 6.2));
            p.line_to(map_pt(square, 9.8, 9.0));
            p.move_to(map_pt(square, 12.6, 6.2));
            p.line_to(map_pt(square, 6.6, 6.2));
            p.cubic_to(
                map_pt(square, 2.8, 6.2),
                map_pt(square, 2.6, 12.2),
                map_pt(square, 7.0, 12.2),
            );
            p.line_to(map_pt(square, 10.6, 12.2));
            push_stroke(scene, square, p, 1.55, color);
        }
        Icon::Speaker | Icon::SpeakerMuted => {
            let body = polyline(
                square,
                &[
                    (2.4, 6.0),
                    (5.0, 6.0),
                    (8.4, 3.0),
                    (8.4, 13.0),
                    (5.0, 10.0),
                    (2.4, 10.0),
                ],
                true,
            );
            push_fill(scene, body, color);
            let mut p = PathData::new();
            if icon == Icon::SpeakerMuted {
                add_segment(&mut p, square, (10.6, 5.8), (14.2, 10.2));
                add_segment(&mut p, square, (14.2, 5.8), (10.6, 10.2));
            } else {
                p.move_to(map_pt(square, 10.6, 5.6));
                p.quad_to(map_pt(square, 12.2, 8.0), map_pt(square, 10.6, 10.4));
                p.move_to(map_pt(square, 12.5, 3.8));
                p.quad_to(map_pt(square, 14.8, 8.0), map_pt(square, 12.5, 12.2));
            }
            push_stroke(scene, square, p, 1.45, color);
        }
        Icon::Pointer => {
            let p = polyline(
                square,
                &[
                    (3.6, 2.2),
                    (12.2, 9.2),
                    (8.4, 9.4),
                    (10.0, 13.0),
                    (8.3, 13.8),
                    (6.7, 10.2),
                    (3.6, 12.6),
                ],
                true,
            );
            push_fill(scene, p, color);
        }
        Icon::Pencil => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 2.8, 13.2));
            p.line_to(map_pt(square, 4.0, 9.4));
            p.line_to(map_pt(square, 10.8, 2.6));
            p.line_to(map_pt(square, 13.4, 5.2));
            p.line_to(map_pt(square, 6.6, 12.0));
            p.close();
            push_stroke(scene, square, p, 1.45, color);
            let mut tip = PathData::new();
            add_segment(&mut tip, square, (9.4, 4.0), (12.0, 6.6));
            push_stroke(scene, square, tip, 1.35, color);
        }
        Icon::Eraser => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 3.4, 10.2));
            p.line_to(map_pt(square, 9.2, 4.4));
            p.line_to(map_pt(square, 13.2, 8.4));
            p.line_to(map_pt(square, 8.8, 12.8));
            p.line_to(map_pt(square, 5.2, 12.8));
            p.close();
            add_segment(&mut p, square, (6.4, 7.2), (10.4, 11.2));
            push_stroke(scene, square, p, 1.45, color);
        }
        Icon::More => {
            for x in [3.6, 8.0, 12.4] {
                scene.push(Command::Circle {
                    center: map_pt(square, x, 8.0),
                    radius: (1.3 * scale).max(1.0),
                    color,
                });
            }
        }
        Icon::Pin | Icon::PinFilled => {
            let head = polyline(
                square,
                &[
                    (5.6, 2.4),
                    (10.4, 2.4),
                    (9.6, 6.4),
                    (11.6, 8.6),
                    (4.4, 8.6),
                    (6.4, 6.4),
                ],
                true,
            );
            if icon == Icon::PinFilled {
                push_fill(scene, head, color);
            } else {
                push_stroke(scene, square, head, 1.4, color);
            }
            let mut needle = PathData::new();
            add_segment(&mut needle, square, (8.0, 8.6), (8.0, 13.8));
            push_stroke(scene, square, needle, 1.5, color);
        }
        Icon::Save => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 2.6, 2.6, 10.8, 10.8, 1.8);
            add_rounded_rect(&mut p, square, 5.0, 2.6, 5.4, 3.6, 0.8);
            add_rounded_rect(&mut p, square, 4.8, 8.8, 6.4, 4.6, 0.8);
            push_stroke(scene, square, p, 1.4, color);
        }
        Icon::Import => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (8.0, 2.4), (8.0, 10.0));
            p.move_to(map_pt(square, 5.2, 7.4));
            p.line_to(map_pt(square, 8.0, 10.4));
            p.line_to(map_pt(square, 10.8, 7.4));
            p.move_to(map_pt(square, 2.8, 10.6));
            p.line_to(map_pt(square, 2.8, 12.6));
            p.quad_to(map_pt(square, 2.8, 13.4), map_pt(square, 3.8, 13.4));
            p.line_to(map_pt(square, 12.2, 13.4));
            p.quad_to(map_pt(square, 13.2, 13.4), map_pt(square, 13.2, 12.6));
            p.line_to(map_pt(square, 13.2, 10.6));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::AddTrack => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (2.4, 4.0), (13.6, 4.0));
            add_segment(&mut p, square, (2.4, 7.6), (10.0, 7.6));
            add_segment(&mut p, square, (2.4, 11.2), (7.6, 11.2));
            add_segment(&mut p, square, (11.2, 8.8), (11.2, 13.8));
            add_segment(&mut p, square, (8.7, 11.3), (13.7, 11.3));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::ZoomFit => {
            let mut p = PathData::new();
            for pts in [
                [(2.6, 5.8), (2.6, 2.6), (5.8, 2.6)],
                [(10.2, 2.6), (13.4, 2.6), (13.4, 5.8)],
                [(2.6, 10.2), (2.6, 13.4), (5.8, 13.4)],
                [(10.2, 13.4), (13.4, 13.4), (13.4, 10.2)],
            ] {
                p.move_to(map_pt(square, pts[0].0, pts[0].1));
                p.line_to(map_pt(square, pts[1].0, pts[1].1));
                p.line_to(map_pt(square, pts[2].0, pts[2].1));
            }
            push_stroke(scene, square, p, 1.55, color);
        }
        Icon::Range => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (6.0, 2.8), (10.0, 2.8));
            add_segment(&mut p, square, (8.0, 2.8), (8.0, 13.2));
            add_segment(&mut p, square, (6.0, 13.2), (10.0, 13.2));
            push_stroke(scene, square, p, 1.55, color);
        }
        Icon::Slice => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (8.0, 2.4), (8.0, 13.6));
            add_segment(&mut p, square, (3.2, 5.2), (5.8, 8.0));
            add_segment(&mut p, square, (5.8, 8.0), (3.2, 10.8));
            add_segment(&mut p, square, (12.8, 5.2), (10.2, 8.0));
            add_segment(&mut p, square, (10.2, 8.0), (12.8, 10.8));
            push_stroke(scene, square, p, 1.45, color);
        }
        Icon::Sliders => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (4.2, 2.6), (4.2, 13.4));
            add_segment(&mut p, square, (8.0, 2.6), (8.0, 13.4));
            add_segment(&mut p, square, (11.8, 2.6), (11.8, 13.4));
            add_segment(&mut p, square, (2.6, 5.4), (5.8, 5.4));
            add_segment(&mut p, square, (6.4, 10.4), (9.6, 10.4));
            add_segment(&mut p, square, (10.2, 6.8), (13.4, 6.8));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::Grid => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 2.6, 2.6, 4.4, 4.4, 1.0);
            add_rounded_rect(&mut p, square, 9.0, 2.6, 4.4, 4.4, 1.0);
            add_rounded_rect(&mut p, square, 2.6, 9.0, 4.4, 4.4, 1.0);
            add_rounded_rect(&mut p, square, 9.0, 9.0, 4.4, 4.4, 1.0);
            push_stroke(scene, square, p, 1.35, color);
        }
        Icon::Waveform => {
            let mut p = PathData::new();
            for (x, h) in [(2.6, 2.2), (5.3, 4.6), (8.0, 5.8), (10.7, 3.8), (13.4, 2.0)] {
                add_segment(&mut p, square, (x, 8.0 - h), (x, 8.0 + h));
            }
            push_stroke(scene, square, p, 1.65, color);
        }
        Icon::Piano => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 2.4, 3.0, 11.2, 10.0, 1.4);
            add_segment(&mut p, square, (6.2, 3.0), (6.2, 9.2));
            add_segment(&mut p, square, (9.8, 3.0), (9.8, 9.2));
            push_stroke(scene, square, p, 1.4, color);
        }
        Icon::Automation => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 2.8, 12.2));
            p.cubic_to(
                map_pt(square, 6.0, 12.2),
                map_pt(square, 6.4, 4.0),
                map_pt(square, 9.6, 4.0),
            );
            p.line_to(map_pt(square, 13.2, 6.2));
            push_stroke(scene, square, p, 1.5, color);
            for (x, y) in [(2.8, 12.2), (9.6, 4.0), (13.2, 6.2)] {
                scene.push(Command::Circle {
                    center: map_pt(square, x, y),
                    radius: (1.45 * scale).max(1.1),
                    color,
                });
            }
        }
        Icon::GraphNodes => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 5.2, 5.0));
            p.cubic_to(
                map_pt(square, 8.0, 5.0),
                map_pt(square, 8.0, 11.0),
                map_pt(square, 10.8, 11.0),
            );
            push_stroke(scene, square, p, 1.45, color);
            let mut boxes = PathData::new();
            add_rounded_rect(&mut boxes, square, 2.2, 3.0, 3.4, 4.0, 1.0);
            add_rounded_rect(&mut boxes, square, 10.4, 9.0, 3.4, 4.0, 1.0);
            push_fill(scene, boxes, color);
        }
        Icon::Sparkle => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 8.0, 2.0));
            p.quad_to(map_pt(square, 8.6, 7.4), map_pt(square, 14.0, 8.0));
            p.quad_to(map_pt(square, 8.6, 8.6), map_pt(square, 8.0, 14.0));
            p.quad_to(map_pt(square, 7.4, 8.6), map_pt(square, 2.0, 8.0));
            p.quad_to(map_pt(square, 7.4, 7.4), map_pt(square, 8.0, 2.0));
            p.close();
            push_fill(scene, p, color);
        }
        Icon::Expand => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (9.4, 6.6), (13.2, 2.8));
            p.move_to(map_pt(square, 9.8, 2.8));
            p.line_to(map_pt(square, 13.2, 2.8));
            p.line_to(map_pt(square, 13.2, 6.2));
            add_segment(&mut p, square, (6.6, 9.4), (2.8, 13.2));
            p.move_to(map_pt(square, 6.2, 13.2));
            p.line_to(map_pt(square, 2.8, 13.2));
            p.line_to(map_pt(square, 2.8, 9.8));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::Collapse => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (13.2, 2.8), (9.4, 6.6));
            p.move_to(map_pt(square, 9.4, 3.4));
            p.line_to(map_pt(square, 9.4, 6.6));
            p.line_to(map_pt(square, 12.6, 6.6));
            add_segment(&mut p, square, (2.8, 13.2), (6.6, 9.4));
            p.move_to(map_pt(square, 6.6, 12.6));
            p.line_to(map_pt(square, 6.6, 9.4));
            p.line_to(map_pt(square, 3.4, 9.4));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::Search => {
            let mut p = PathData::new();
            let c = map_pt(square, 6.8, 6.8);
            let r = 4.0 * scale;
            scene.push(Command::Arc {
                center: c,
                radius: r,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: (1.55 * scale).max(1.1),
                color,
            });
            add_segment(&mut p, square, (9.9, 9.9), (13.4, 13.4));
            push_stroke(scene, square, p, 1.65, color);
        }
        Icon::Folder => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 2.4, 4.4));
            p.line_to(map_pt(square, 6.4, 4.4));
            p.line_to(map_pt(square, 7.8, 5.8));
            p.line_to(map_pt(square, 13.6, 5.8));
            p.line_to(map_pt(square, 13.6, 12.4));
            p.line_to(map_pt(square, 2.4, 12.4));
            p.close();
            push_stroke(scene, square, p, 1.45, color);
        }
        Icon::Settings => {
            let c = map_pt(square, 8.0, 8.0);
            scene.push(Command::Arc {
                center: c,
                radius: (2.4 * scale).max(1.3),
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: (1.45 * scale).max(1.1),
                color,
            });
            let mut p = PathData::new();
            for i in 0..8 {
                let a = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (cs, sn) = (a.cos(), a.sin());
                add_segment(
                    &mut p,
                    square,
                    (8.0 + cs * 3.8, 8.0 + sn * 3.8),
                    (8.0 + cs * 5.7, 8.0 + sn * 5.7),
                );
            }
            push_stroke(scene, square, p, 1.45, color);
        }
        Icon::PanelLeft => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 2.2, 2.8, 11.6, 10.4, 1.8);
            add_segment(&mut p, square, (6.0, 2.8), (6.0, 13.2));
            push_stroke(scene, square, p, 1.4, color);
        }
        Icon::PanelBottom => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 2.2, 2.8, 11.6, 10.4, 1.8);
            add_segment(&mut p, square, (2.2, 9.6), (13.8, 9.6));
            push_stroke(scene, square, p, 1.4, color);
        }
        Icon::PanelRight => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 2.2, 2.8, 11.6, 10.4, 1.8);
            add_segment(&mut p, square, (10.0, 2.8), (10.0, 13.2));
            push_stroke(scene, square, p, 1.4, color);
        }
        Icon::Snowflake => {
            let mut p = PathData::new();
            for i in 0..3 {
                let a = (i as f32) * (std::f32::consts::PI / 3.0);
                let (cs, sn) = (a.cos(), a.sin());
                add_segment(
                    &mut p,
                    square,
                    (8.0 - cs * 5.4, 8.0 - sn * 5.4),
                    (8.0 + cs * 5.4, 8.0 + sn * 5.4),
                );
            }
            push_stroke(scene, square, p, 1.4, color);
        }
        Icon::Snap => {
            let mut p = PathData::new();
            p.move_to(map_pt(square, 4.4, 3.0));
            p.line_to(map_pt(square, 4.4, 8.4));
            p.cubic_to(
                map_pt(square, 4.4, 13.4),
                map_pt(square, 11.6, 13.4),
                map_pt(square, 11.6, 8.4),
            );
            p.line_to(map_pt(square, 11.6, 3.0));
            add_segment(&mut p, square, (3.4, 5.4), (5.4, 5.4));
            add_segment(&mut p, square, (10.6, 5.4), (12.6, 5.4));
            push_stroke(scene, square, p, 1.55, color);
        }
        Icon::Follow => {
            let mut p = PathData::new();
            add_segment(&mut p, square, (5.2, 2.6), (5.2, 13.4));
            add_segment(&mut p, square, (7.4, 8.0), (13.0, 8.0));
            p.move_to(map_pt(square, 10.4, 5.4));
            p.line_to(map_pt(square, 13.0, 8.0));
            p.line_to(map_pt(square, 10.4, 10.6));
            push_stroke(scene, square, p, 1.5, color);
        }
        Icon::Waves => {
            let mut p = PathData::new();
            for y in [5.4, 8.4, 11.4] {
                p.move_to(map_pt(square, 2.2, y));
                p.quad_to(map_pt(square, 5.1, y - 1.6), map_pt(square, 8.0, y));
                p.quad_to(map_pt(square, 10.9, y + 1.6), map_pt(square, 13.8, y));
            }
            push_stroke(scene, square, p, 1.45, color);
        }
        Icon::Command => {
            let mut p = PathData::new();
            add_rounded_rect(&mut p, square, 5.8, 5.8, 4.4, 4.4, 0.4);
            add_rounded_rect(&mut p, square, 2.6, 2.6, 3.2, 3.2, 1.4);
            add_rounded_rect(&mut p, square, 10.2, 2.6, 3.2, 3.2, 1.4);
            add_rounded_rect(&mut p, square, 2.6, 10.2, 3.2, 3.2, 1.4);
            add_rounded_rect(&mut p, square, 10.2, 10.2, 3.2, 3.2, 1.4);
            push_stroke(scene, square, p, 1.35, color);
        }
    }
}
