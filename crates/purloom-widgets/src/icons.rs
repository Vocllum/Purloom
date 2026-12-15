//! Crisp 1.5px vector icon renderer built purely on `purloom_gfx::Command` primitives.

use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};

/// Vector icons for Purloom Studio v2 topbar, arranger toolbar, inspector, dock, and footer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Hamburger,
    Undo,
    Redo,
    Save,
    Export,
    Stop,
    Play,
    Power,
    Record,
    Loop,
    Metronome,
    Automation,
    Search,
    Folder,
    Synth,
    Filter,
    Reverb,
    Collapse,
    Expand,
    ChevronUp,
    ChevronLeft,
    PanelLeft,
    PanelBottom,
    PanelRight,
    LayoutEdit,
    Gear,
    Plus,
    Minus,
    Close,
    Link,
    Remote,
    Follow,
    Split,
    Duplicate,
    Consolidate,
    Quantize,
    Bounce,
    Pointer,
    Draw,
    Slice,
    Pin,
    Check,
    DotsHorizontal,
    TrackAudio,
    TrackMidi,
    WaveSaw,
    WaveSquare,
    WaveTriangle,
    WaveSine,
    SkipBack,
    Minimize,
    Maximize,
    Grid,
    Range,
    Layers,
    Reverse,
    Normalize,
    Trash,
}

impl Icon {
    #[rustfmt::skip]
    pub const ALL: &'static [Icon] = &[
        Self::Hamburger, Self::Undo, Self::Redo, Self::Save, Self::Export, Self::Stop,
        Self::Play, Self::Record, Self::Loop, Self::Metronome, Self::Automation, Self::Search,
        Self::Folder, Self::Synth, Self::Filter, Self::Reverb, Self::Collapse, Self::Expand,
        Self::ChevronUp, Self::ChevronLeft, Self::PanelLeft, Self::PanelBottom, Self::PanelRight,
        Self::LayoutEdit, Self::Gear, Self::Plus, Self::Minus, Self::Close, Self::Link,
        Self::Remote, Self::Follow, Self::Split, Self::Duplicate, Self::Consolidate,
        Self::Quantize, Self::Bounce, Self::Pointer, Self::Draw, Self::Slice, Self::Pin,
        Self::Check, Self::DotsHorizontal, Self::TrackAudio, Self::TrackMidi, Self::WaveSaw,
        Self::WaveSquare, Self::WaveTriangle, Self::WaveSine, Self::SkipBack, Self::Minimize,
        Self::Maximize, Self::Grid, Self::Range, Self::Layers, Self::Reverse, Self::Normalize,
        Self::Trash,
    ];
}

struct Canvas<'a> {
    x0: f32,
    y0: f32,
    s: f32,
    w: f32,
    color: Color,
    cmds: &'a mut Vec<Command>,
}

impl Canvas<'_> {
    fn pt(&self, nx: f32, ny: f32) -> Point {
        Point::new(self.x0 + nx * self.s, self.y0 + ny * self.s)
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.cmds.push(Command::Line {
            from: self.pt(x0, y0),
            to: self.pt(x1, y1),
            width: self.w,
            color: self.color,
        });
    }

    fn poly_stroke(&mut self, pts: &[(f32, f32)], close: bool) {
        let mut p = PathData::new();
        for (i, &(x, y)) in pts.iter().enumerate() {
            if i == 0 {
                p.move_to(self.pt(x, y));
            } else {
                p.line_to(self.pt(x, y));
            }
        }
        if close {
            p.close();
        }
        self.stroke_path(p);
    }

    fn stroke_path(&mut self, path: PathData) {
        let mut style = StrokeStyle::new(self.w, self.color);
        style.cap = LineCapStyle::Round;
        style.join = LineJoinStyle::Round;
        self.cmds.push(Command::Path {
            path: Arc::new(path),
            fill: None,
            stroke: Some(style),
        });
    }

    fn outline_box(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.cmds.push(Command::Outline {
            rect: Rect::new(
                self.x0 + x * self.s,
                self.y0 + y * self.s,
                w * self.s,
                h * self.s,
            ),
            radius: r * self.s,
            width: self.w,
            color: self.color,
        });
    }

    fn fill_box(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.cmds.push(Command::Rect {
            rect: Rect::new(
                self.x0 + x * self.s,
                self.y0 + y * self.s,
                w * self.s,
                h * self.s,
            ),
            radius: r * self.s,
            color: self.color,
        });
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32) {
        self.cmds.push(Command::Circle {
            center: self.pt(cx, cy),
            radius: r * self.s,
            color: self.color,
        });
    }

    fn ring(&mut self, cx: f32, cy: f32, r: f32) {
        self.cmds.push(Command::Arc {
            center: self.pt(cx, cy),
            radius: r * self.s,
            start: 0.0,
            sweep: TAU,
            width: self.w,
            color: self.color,
        });
    }

    fn arc(&mut self, cx: f32, cy: f32, r: f32, start: f32, sweep: f32) {
        self.cmds.push(Command::Arc {
            center: self.pt(cx, cy),
            radius: r * self.s,
            start,
            sweep,
            width: self.w,
            color: self.color,
        });
    }
}

/// Draws `icon` centered inside `rect` at crisp ~1.5px stroke weight.
pub fn draw_icon(icon: Icon, rect: Rect, color: Color, cmds: &mut Vec<Command>) {
    if rect.is_empty() {
        return;
    }
    let s = rect.width.min(rect.height);
    let c = rect.center();
    let w = (s * 0.105).clamp(1.15, 1.9);
    let mut g = Canvas {
        x0: c.x - s * 0.5,
        y0: c.y - s * 0.5,
        s,
        w,
        color,
        cmds,
    };
    draw_icon_impl(icon, &mut g);
}

fn draw_icon_impl(icon: Icon, g: &mut Canvas<'_>) {
    match icon {
        Icon::Hamburger => {
            g.line(0.16, 0.28, 0.84, 0.28);
            g.line(0.16, 0.50, 0.84, 0.50);
            g.line(0.16, 0.72, 0.84, 0.72);
        }
        Icon::Undo => {
            g.arc(0.56, 0.58, 0.24, -FRAC_PI_2, PI);
            g.line(0.24, 0.34, 0.56, 0.34);
            g.poly_stroke(&[(0.38, 0.20), (0.22, 0.34), (0.38, 0.48)], false);
        }
        Icon::Redo => {
            g.arc(0.44, 0.58, 0.24, FRAC_PI_2, PI);
            g.line(0.44, 0.34, 0.76, 0.34);
            g.poly_stroke(&[(0.62, 0.20), (0.78, 0.34), (0.62, 0.48)], false);
        }
        Icon::Save => {
            g.outline_box(0.16, 0.16, 0.68, 0.68, 0.10);
            g.outline_box(0.30, 0.16, 0.36, 0.24, 0.04);
            g.outline_box(0.30, 0.54, 0.40, 0.30, 0.04);
        }
        Icon::Export => {
            g.poly_stroke(
                &[(0.20, 0.58), (0.20, 0.82), (0.80, 0.82), (0.80, 0.58)],
                false,
            );
            g.line(0.50, 0.62, 0.50, 0.18);
            g.poly_stroke(&[(0.34, 0.34), (0.50, 0.18), (0.66, 0.34)], false);
        }
        Icon::Stop => g.fill_box(0.24, 0.24, 0.52, 0.52, 0.08),
        Icon::Play => g.cmds.push(Command::Polygon {
            points: vec![g.pt(0.28, 0.20), g.pt(0.80, 0.50), g.pt(0.28, 0.80)],
            color: g.color,
        }),
        Icon::Power => {
            g.arc(0.5, 0.54, 0.32, -FRAC_PI_2 + 0.62, TAU - 1.24);
            g.line(0.5, 0.10, 0.5, 0.51);
        }
        Icon::Record => g.circle(0.50, 0.50, 0.28),
        Icon::Loop => {
            g.poly_stroke(&[(0.20, 0.44), (0.20, 0.32), (0.76, 0.32)], false);
            g.poly_stroke(&[(0.64, 0.20), (0.78, 0.32), (0.64, 0.44)], false);
            g.poly_stroke(&[(0.80, 0.56), (0.80, 0.68), (0.24, 0.68)], false);
            g.poly_stroke(&[(0.36, 0.56), (0.22, 0.68), (0.36, 0.80)], false);
        }
        Icon::Metronome => {
            g.poly_stroke(
                &[(0.24, 0.84), (0.42, 0.18), (0.58, 0.18), (0.76, 0.84)],
                true,
            );
            g.line(0.50, 0.72, 0.74, 0.28);
            g.circle(0.67, 0.41, 0.06);
        }
        Icon::Automation => {
            g.poly_stroke(
                &[(0.18, 0.74), (0.44, 0.34), (0.66, 0.60), (0.84, 0.26)],
                false,
            );
            g.circle(0.44, 0.34, 0.075);
            g.circle(0.84, 0.26, 0.075);
        }
        Icon::Search => {
            g.ring(0.44, 0.44, 0.24);
            g.line(0.62, 0.62, 0.84, 0.84);
        }
        Icon::Folder => g.poly_stroke(
            &[
                (0.14, 0.26),
                (0.40, 0.26),
                (0.48, 0.36),
                (0.86, 0.36),
                (0.86, 0.78),
                (0.14, 0.78),
            ],
            true,
        ),
        Icon::Synth => {
            g.outline_box(0.14, 0.20, 0.72, 0.60, 0.08);
            g.line(0.36, 0.20, 0.36, 0.80);
            g.line(0.62, 0.20, 0.62, 0.80);
            g.fill_box(0.30, 0.20, 0.12, 0.36, 0.02);
            g.fill_box(0.56, 0.20, 0.12, 0.36, 0.02);
        }
        Icon::Filter => {
            let mut p = PathData::new();
            p.move_to(g.pt(0.14, 0.42));
            p.line_to(g.pt(0.46, 0.42));
            p.quad_to(g.pt(0.60, 0.22), g.pt(0.66, 0.42));
            p.line_to(g.pt(0.86, 0.80));
            g.stroke_path(p);
        }
        Icon::Reverb => {
            g.arc(0.50, 0.50, 0.14, -0.7, 1.4);
            g.arc(0.50, 0.50, 0.28, -0.8, 1.6);
            g.arc(0.50, 0.50, 0.40, -0.85, 1.7);
            g.circle(0.32, 0.50, 0.08);
        }
        Icon::Collapse => g.poly_stroke(&[(0.24, 0.38), (0.50, 0.64), (0.76, 0.38)], false),
        Icon::Expand => g.poly_stroke(&[(0.38, 0.24), (0.64, 0.50), (0.38, 0.76)], false),
        Icon::ChevronUp => g.poly_stroke(&[(0.24, 0.62), (0.50, 0.36), (0.76, 0.62)], false),
        Icon::ChevronLeft => g.poly_stroke(&[(0.62, 0.24), (0.36, 0.50), (0.62, 0.76)], false),
        Icon::PanelLeft => {
            g.outline_box(0.14, 0.18, 0.72, 0.64, 0.10);
            g.line(0.38, 0.18, 0.38, 0.82);
        }
        Icon::PanelBottom => {
            g.outline_box(0.14, 0.18, 0.72, 0.64, 0.10);
            g.line(0.14, 0.60, 0.86, 0.60);
        }
        Icon::PanelRight => {
            g.outline_box(0.14, 0.18, 0.72, 0.64, 0.10);
            g.line(0.62, 0.18, 0.62, 0.82);
        }
        Icon::LayoutEdit => {
            for &x in &[0.36, 0.64] {
                for &y in &[0.26, 0.50, 0.74] {
                    g.circle(x, y, 0.075);
                }
            }
        }
        Icon::Gear => {
            g.ring(0.50, 0.50, 0.20);
            for i in 0..8 {
                let a = i as f32 * (TAU / 8.0);
                g.line(
                    0.50 + a.cos() * 0.26,
                    0.50 + a.sin() * 0.26,
                    0.50 + a.cos() * 0.38,
                    0.50 + a.sin() * 0.38,
                );
            }
        }
        Icon::Plus => {
            g.line(0.50, 0.20, 0.50, 0.80);
            g.line(0.20, 0.50, 0.80, 0.50);
        }
        Icon::Minus => g.line(0.20, 0.50, 0.80, 0.50),
        Icon::Close => {
            g.line(0.24, 0.24, 0.76, 0.76);
            g.line(0.76, 0.24, 0.24, 0.76);
        }
        Icon::Trash => {
            g.line(0.16, 0.28, 0.84, 0.28);
            g.poly_stroke(
                &[(0.38, 0.27), (0.38, 0.15), (0.62, 0.15), (0.62, 0.27)],
                false,
            );
            g.poly_stroke(
                &[(0.25, 0.32), (0.30, 0.83), (0.70, 0.83), (0.75, 0.32)],
                false,
            );
            g.line(0.42, 0.44, 0.43, 0.68);
            g.line(0.58, 0.44, 0.57, 0.68);
        }
        Icon::Link => {
            g.outline_box(0.14, 0.36, 0.38, 0.28, 0.14);
            g.outline_box(0.48, 0.36, 0.38, 0.28, 0.14);
            g.line(0.40, 0.50, 0.60, 0.50);
        }
        Icon::Remote => {
            g.outline_box(0.16, 0.20, 0.68, 0.46, 0.08);
            g.line(0.36, 0.80, 0.64, 0.80);
            g.line(0.50, 0.66, 0.50, 0.80);
        }
        Icon::Follow => {
            g.line(0.18, 0.50, 0.66, 0.50);
            g.poly_stroke(&[(0.50, 0.32), (0.68, 0.50), (0.50, 0.68)], false);
            g.line(0.82, 0.24, 0.82, 0.76);
        }
        Icon::Split => {
            g.line(0.50, 0.16, 0.50, 0.84);
            g.poly_stroke(&[(0.34, 0.36), (0.20, 0.50), (0.34, 0.64)], false);
            g.poly_stroke(&[(0.66, 0.36), (0.80, 0.50), (0.66, 0.64)], false);
        }
        Icon::Duplicate => {
            g.outline_box(0.16, 0.16, 0.46, 0.46, 0.08);
            g.outline_box(0.38, 0.38, 0.46, 0.46, 0.08);
        }
        Icon::Consolidate => {
            g.line(0.12, 0.50, 0.36, 0.50);
            g.poly_stroke(&[(0.24, 0.34), (0.38, 0.50), (0.24, 0.66)], false);
            g.line(0.88, 0.50, 0.64, 0.50);
            g.poly_stroke(&[(0.76, 0.34), (0.62, 0.50), (0.76, 0.66)], false);
            g.fill_box(0.45, 0.22, 0.10, 0.56, 0.03);
        }
        Icon::Quantize => {
            g.line(0.24, 0.20, 0.24, 0.80);
            g.line(0.50, 0.20, 0.50, 0.80);
            g.line(0.76, 0.20, 0.76, 0.80);
            g.fill_box(0.24, 0.34, 0.22, 0.14, 0.04);
            g.fill_box(0.50, 0.54, 0.22, 0.14, 0.04);
        }
        Icon::Bounce => {
            g.line(0.50, 0.16, 0.50, 0.60);
            g.poly_stroke(&[(0.34, 0.44), (0.50, 0.60), (0.66, 0.44)], false);
            g.poly_stroke(
                &[(0.18, 0.64), (0.18, 0.82), (0.82, 0.82), (0.82, 0.64)],
                false,
            );
        }
        Icon::Pointer => g.poly_stroke(
            &[
                (0.24, 0.16),
                (0.24, 0.78),
                (0.42, 0.60),
                (0.56, 0.84),
                (0.68, 0.78),
                (0.54, 0.54),
                (0.78, 0.54),
            ],
            true,
        ),
        Icon::Draw => {
            g.poly_stroke(
                &[
                    (0.20, 0.80),
                    (0.26, 0.58),
                    (0.68, 0.16),
                    (0.84, 0.32),
                    (0.42, 0.74),
                ],
                true,
            );
        }
        Icon::Slice => {
            g.ring(0.28, 0.70, 0.12);
            g.ring(0.72, 0.70, 0.12);
            g.line(0.36, 0.60, 0.68, 0.20);
            g.line(0.64, 0.60, 0.32, 0.20);
        }
        Icon::Pin => {
            g.line(0.50, 0.58, 0.50, 0.86);
            g.poly_stroke(
                &[
                    (0.32, 0.20),
                    (0.68, 0.20),
                    (0.60, 0.44),
                    (0.72, 0.58),
                    (0.28, 0.58),
                    (0.40, 0.44),
                ],
                true,
            );
        }
        Icon::Check => g.poly_stroke(&[(0.20, 0.52), (0.42, 0.74), (0.82, 0.28)], false),
        Icon::DotsHorizontal => {
            g.circle(0.24, 0.50, 0.08);
            g.circle(0.50, 0.50, 0.08);
            g.circle(0.76, 0.50, 0.08);
        }
        Icon::TrackAudio => {
            for &(x, h) in &[
                (0.18, 0.18),
                (0.34, 0.48),
                (0.50, 0.64),
                (0.66, 0.38),
                (0.82, 0.22),
            ] {
                g.line(x, 0.50 - h * 0.5, x, 0.50 + h * 0.5);
            }
        }
        Icon::TrackMidi => {
            g.line(0.18, 0.30, 0.52, 0.30);
            g.line(0.38, 0.50, 0.82, 0.50);
            g.line(0.24, 0.70, 0.64, 0.70);
        }
        Icon::WaveSaw => g.poly_stroke(
            &[(0.16, 0.74), (0.50, 0.26), (0.50, 0.74), (0.84, 0.26)],
            false,
        ),
        Icon::WaveSquare => {
            g.poly_stroke(
                &[
                    (0.14, 0.72),
                    (0.14, 0.28),
                    (0.50, 0.28),
                    (0.50, 0.72),
                    (0.86, 0.72),
                    (0.86, 0.28),
                ],
                false,
            );
        }
        Icon::WaveTriangle => g.poly_stroke(
            &[(0.14, 0.50), (0.34, 0.24), (0.66, 0.76), (0.86, 0.50)],
            false,
        ),
        Icon::WaveSine => {
            let mut p = PathData::new();
            p.move_to(g.pt(0.14, 0.50));
            p.quad_to(g.pt(0.32, 0.10), g.pt(0.50, 0.50));
            p.quad_to(g.pt(0.68, 0.90), g.pt(0.86, 0.50));
            g.stroke_path(p);
        }
        Icon::SkipBack => {
            g.line(0.22, 0.22, 0.22, 0.78);
            g.cmds.push(Command::Polygon {
                points: vec![g.pt(0.78, 0.22), g.pt(0.30, 0.50), g.pt(0.78, 0.78)],
                color: g.color,
            });
        }
        Icon::Minimize => g.line(0.20, 0.54, 0.80, 0.54),
        Icon::Maximize => g.outline_box(0.20, 0.20, 0.60, 0.60, 0.06),
        Icon::Grid => {
            g.outline_box(0.16, 0.16, 0.28, 0.28, 0.06);
            g.outline_box(0.56, 0.16, 0.28, 0.28, 0.06);
            g.outline_box(0.16, 0.56, 0.28, 0.28, 0.06);
            g.outline_box(0.56, 0.56, 0.28, 0.28, 0.06);
        }
        Icon::Range => {
            g.poly_stroke(
                &[(0.28, 0.20), (0.16, 0.20), (0.16, 0.80), (0.28, 0.80)],
                false,
            );
            g.poly_stroke(
                &[(0.72, 0.20), (0.84, 0.20), (0.84, 0.80), (0.72, 0.80)],
                false,
            );
            g.line(0.32, 0.50, 0.68, 0.50);
        }
        Icon::Layers => {
            g.poly_stroke(
                &[(0.50, 0.18), (0.84, 0.36), (0.50, 0.54), (0.16, 0.36)],
                true,
            );
            g.poly_stroke(&[(0.16, 0.56), (0.50, 0.74), (0.84, 0.56)], false);
            g.poly_stroke(&[(0.16, 0.72), (0.50, 0.90), (0.84, 0.72)], false);
        }
        Icon::Reverse => {
            g.poly_stroke(&[(0.80, 0.34), (0.24, 0.34), (0.40, 0.18)], false);
            g.poly_stroke(&[(0.20, 0.66), (0.76, 0.66), (0.60, 0.82)], false);
        }
        Icon::Normalize => {
            g.line(0.16, 0.20, 0.84, 0.20);
            g.line(0.16, 0.82, 0.84, 0.82);
            g.line(0.50, 0.76, 0.50, 0.30);
            g.poly_stroke(&[(0.34, 0.44), (0.50, 0.28), (0.66, 0.44)], false);
            g.line(0.26, 0.58, 0.26, 0.82);
            g.line(0.74, 0.52, 0.74, 0.82);
        }
    }
}
