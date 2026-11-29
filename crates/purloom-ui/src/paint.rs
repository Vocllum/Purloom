use std::sync::{Arc, OnceLock};

use purloom_gfx::{Backdrop as GfxBackdrop, Color, Command, Mask, Point, Rect, Scene};

use crate::layout::inset;
use crate::theme::{
    ControlCraft, Theme, BORDER_SUBTLE, HIGHLIGHT, PIXEL_GAP, PIXEL_OFF, PIXEL_ON, PIXEL_SIZE,
    RADIUS_CONTROL, SHADOW, STITCH_DASH, STITCH_GAP, STITCH_WIDTH, TWILL_RIB_PX, TWILL_TILE,
};
use crate::Ui;

const MAX_DASHES_PER_SIDE: usize = 4096;

const SHADOW_REACH: f32 = 1.2;

#[allow(dead_code)]
pub(crate) fn soft_shadow(
    scene: &mut Scene,
    rect: Rect,
    radius: f32,
    lift: f32,
    layers: u32,
    strength: f32,
) {
    soft_shadow_colored(scene, rect, radius, lift, layers, strength, SHADOW);
}

pub(crate) fn soft_shadow_colored(
    scene: &mut Scene,
    rect: Rect,
    radius: f32,
    lift: f32,
    layers: u32,
    strength: f32,
    shadow_color: Color,
) {
    let step = lift.max(1.0) * SHADOW_REACH / layers.max(1) as f32;
    let alpha = strength / layers.max(1) as f32;
    for layer in 1..=layers {
        let spread = step * layer as f32;
        scene.push(Command::Rect {
            rect: Rect::new(
                rect.x - spread,
                rect.y + lift - spread,
                rect.width + 2.0 * spread,
                rect.height + 2.0 * spread,
            ),
            radius: radius + spread,
            color: shadow_color.with_alpha(alpha),
        });
    }
}

#[allow(dead_code)]
pub(crate) fn raised(scene: &mut Scene, rect: Rect, top: Color, bottom: Color) {
    raised_styled(
        scene,
        rect,
        RADIUS_CONTROL,
        top,
        bottom,
        HIGHLIGHT,
        BORDER_SUBTLE,
        SHADOW,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn raised_styled(
    scene: &mut Scene,
    rect: Rect,
    radius: f32,
    top: Color,
    bottom: Color,
    highlight: Color,
    border: Color,
    shadow: Color,
) {
    soft_shadow_colored(scene, rect, radius, 1.0, 1, 0.18, shadow);
    scene.push(Command::Gradient {
        rect,
        radius,
        top,
        bottom,
    });
    let edge = Rect::new(rect.x, rect.y + 1.0, rect.width, 1.0);
    scene.push(Command::Rect {
        rect: inset(edge, radius, 0.0),
        radius: 0.0,
        color: highlight.with_alpha(0.8),
    });
    scene.push(Command::Outline {
        rect,
        radius,
        width: 1.0,
        color: border,
    });
}

/// Draws a dashed outline around `rect` using short line segments along all four edges.
pub(crate) fn dashed_rect(
    scene: &mut Scene,
    rect: Rect,
    dash_len: f32,
    gap_len: f32,
    width: f32,
    color: Color,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 || width <= 0.0 {
        return;
    }
    let dash_len = dash_len.max(1.0);
    let period = dash_len + gap_len.max(1.0);
    let draw_edge = |scene: &mut Scene, fixed: f32, start: f32, end: f32, horizontal: bool| {
        let mut cursor = start;
        let mut count = 0;
        while cursor < end && count < MAX_DASHES_PER_SIDE {
            let stop = (cursor + dash_len).min(end);
            if stop - cursor >= 0.5 {
                let (from, to) = if horizontal {
                    (Point::new(cursor, fixed), Point::new(stop, fixed))
                } else {
                    (Point::new(fixed, cursor), Point::new(fixed, stop))
                };
                scene.push(Command::Line {
                    from,
                    to,
                    width,
                    color,
                });
            }
            cursor += period;
            count += 1;
        }
    };
    let half = width * 0.5;
    let left = rect.x + half;
    let right = (rect.right() - half).max(left);
    let top = rect.y + half;
    let bottom = (rect.bottom() - half).max(top);
    draw_edge(scene, top, left, right, true);
    draw_edge(scene, bottom, left, right, true);
    draw_edge(scene, left, top, bottom, false);
    draw_edge(scene, right, top, bottom, false);
}

fn dash(scene: &mut Scene, from: Point, to: Point, color: Color) {
    scene.push(Command::Line {
        from,
        to,
        width: STITCH_WIDTH,
        color,
    });
}

pub(crate) fn stitch(scene: &mut Scene, rect: Rect, visible: Rect, color: Color) {
    let hem = 3.0;
    let inner = Rect::new(
        rect.x + hem,
        rect.y + hem,
        rect.width - 2.0 * hem,
        rect.height - 2.0 * hem,
    );
    if inner.width <= 0.0 || inner.height <= 0.0 {
        return;
    }
    let period = STITCH_DASH + STITCH_GAP;
    let cap = STITCH_WIDTH / 2.0;
    let room = Rect::new(
        visible.x + cap,
        visible.y + cap,
        (visible.width - STITCH_WIDTH).max(0.0),
        (visible.height - STITCH_WIDTH).max(0.0),
    );
    let mut dashes = |fixed: f32, along: (f32, f32), limit: (f32, f32), horizontal: bool| {
        let (low, high) = (limit.0.max(along.0), limit.1.min(along.1));
        let origin = f64::from(along.0);
        let step = f64::from(period);
        let first = ((f64::from(low) - origin) / step).floor().max(0.0);
        for count in 0..MAX_DASHES_PER_SIDE {
            let begin = origin + (first + count as f64) * step;
            if begin >= f64::from(high) {
                break;
            }
            let from = (begin as f32).max(low);
            let to = ((begin + f64::from(STITCH_DASH)) as f32)
                .min(along.1)
                .min(high);
            if to - from < 0.5 {
                continue;
            }
            let (a, b) = if horizontal {
                (Point::new(from, fixed), Point::new(to, fixed))
            } else {
                (Point::new(fixed, from), Point::new(fixed, to))
            };
            dash(scene, a, b, color);
        }
    };
    for y in [inner.y, inner.bottom()] {
        if y >= room.y && y <= room.bottom() {
            dashes(y, (inner.x, inner.right()), (room.x, room.right()), true);
        }
    }
    for x in [inner.x, inner.right()] {
        if x >= room.x && x <= room.right() {
            dashes(x, (inner.y, inner.bottom()), (room.y, room.bottom()), false);
        }
    }
}

#[allow(dead_code)]
pub(crate) fn pixel_loader(scene: &mut Scene, origin: Point, seconds: f64) {
    pixel_loader_colored(scene, origin, seconds, PIXEL_ON, PIXEL_OFF);
}

pub(crate) fn pixel_loader_colored(
    scene: &mut Scene,
    origin: Point,
    seconds: f64,
    on: Color,
    off: Color,
) {
    let cell = PIXEL_SIZE + PIXEL_GAP;
    let sweep = ((seconds * 4.0).rem_euclid(7.0)) as f32 - 0.5;
    for row in 0..3_u8 {
        for column in 0..3_u8 {
            let distance = (f32::from(row + column) - sweep).abs();
            let level = (1.0 - distance / 1.6).clamp(0.0, 1.0);
            scene.push(Command::Rect {
                rect: Rect::new(
                    origin.x + f32::from(column) * cell,
                    origin.y + f32::from(row) * cell,
                    PIXEL_SIZE,
                    PIXEL_SIZE,
                ),
                radius: 1.0,
                color: off.mix(on, level),
            });
        }
    }
}

pub(crate) fn pixel_loader_size() -> f32 {
    3.0 * PIXEL_SIZE + 2.0 * PIXEL_GAP
}

#[allow(dead_code)]
pub(crate) fn arrow_arc(
    scene: &mut Scene,
    center: Point,
    side: f32,
    width: f32,
    color: Color,
    (start, sweep): (f32, f32),
) {
    let radius = (side / 2.0 - 1.5).max(1.0);
    scene.push(Command::Arc {
        center,
        radius,
        start,
        sweep,
        width,
        color,
    });
    let end = start + sweep;
    let direction = if sweep < 0.0 { -1.0 } else { 1.0 };
    let (radial, along) = (
        Point::new(end.cos(), end.sin()),
        Point::new(-end.sin() * direction, end.cos() * direction),
    );
    let tip = Point::new(
        center.x + radial.x * radius + along.x * 4.0,
        center.y + radial.y * radius + along.y * 4.0,
    );
    let wing = |sign: f32| {
        Point::new(
            center.x + radial.x * (radius + sign * 3.2),
            center.y + radial.y * (radius + sign * 3.2),
        )
    };
    scene.push(Command::Polygon {
        points: vec![tip, wing(1.0), wing(-1.0)],
        color,
    });
}

#[allow(dead_code)]
pub(crate) fn loop_arrow(scene: &mut Scene, center: Point, side: f32, width: f32, color: Color) {
    let (start, sweep) = (-0.35 * std::f32::consts::PI, 1.5 * std::f32::consts::PI);
    arrow_arc(scene, center, side, width, color, (start, sweep));
}

#[allow(dead_code)]
pub(crate) fn undo_arrow(scene: &mut Scene, center: Point, side: f32, width: f32, color: Color) {
    let pi = std::f32::consts::PI;
    arrow_arc(scene, center, side, width, color, (0.2 * pi, -1.2 * pi));
}

#[allow(dead_code)]
pub(crate) fn redo_arrow(scene: &mut Scene, center: Point, side: f32, width: f32, color: Color) {
    let pi = std::f32::consts::PI;
    arrow_arc(scene, center, side, width, color, (0.8 * pi, 1.2 * pi));
}

#[allow(dead_code)]
pub(crate) fn speaker(scene: &mut Scene, center: Point, side: f32, color: Color, muted: bool) {
    let unit = side / 12.0;
    let at = |x: f32, y: f32| Point::new(center.x + x * unit, center.y + y * unit);
    scene.push(Command::Rect {
        rect: Rect::new(
            center.x - 5.5 * unit,
            center.y - 2.5 * unit,
            3.0 * unit,
            5.0 * unit,
        ),
        radius: 0.0,
        color,
    });
    scene.push(Command::Polygon {
        points: vec![at(-3.0, -2.5), at(0.5, -5.5), at(0.5, 5.5), at(-3.0, 2.5)],
        color,
    });
    let width = 1.5 * unit;
    if muted {
        for (from, to) in [((1.5, -2.0), (5.0, 2.0)), ((1.5, 2.0), (5.0, -2.0))] {
            scene.push(Command::Line {
                from: at(from.0, from.1),
                to: at(to.0, to.1),
                width,
                color,
            });
        }
        return;
    }
    for radius in [2.3, 4.3] {
        scene.push(Command::Arc {
            center: at(0.5, 0.0),
            radius: radius * unit,
            start: -std::f32::consts::FRAC_PI_4,
            sweep: std::f32::consts::FRAC_PI_2,
            width,
            color,
        });
    }
}

fn twill_tile() -> Arc<Mask> {
    static TWILL_MASK: OnceLock<Arc<Mask>> = OnceLock::new();
    TWILL_MASK
        .get_or_init(|| {
            let side = TWILL_TILE;
            let coverage = (0..side * side)
                .map(|index| {
                    let (x, y) = (index % side, index / side);
                    if (x + y) % side < TWILL_RIB_PX {
                        255
                    } else {
                        0
                    }
                })
                .collect();
            Arc::new(Mask::new(side, side, coverage).expect("TWILL_TILE mask is valid"))
        })
        .clone()
}

impl Ui {
    pub(crate) fn twill(&mut self, area: Rect) {
        if area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        let color = self.theme().palette.twill_rib;
        let mask = twill_tile();
        self.scene().push(Command::Tile {
            rect: area,
            mask,
            color,
        });
    }
}

/// Paints a Dia-style floating studio island with soft analytic shadow, theme-craft surface,
/// subtle top-edge light catch, and whisper hairline border (eliminating harsh 1px wireframes).
pub fn floating_island(scene: &mut Scene, rect: Rect, radius: f32, theme: &Theme) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let p = &theme.palette;
    let dark = theme.is_dark();
    let r = theme.radius(radius);

    scene.push(Command::Shadow {
        rect,
        radius: r,
        blur: if dark { 14.0 } else { 10.0 },
        spread: 0.0,
        offset: Point::new(0.0, if dark { 3.0 } else { 2.0 }),
        color: p.shadow.with_alpha(if dark { 0.42 } else { 0.07 }),
    });

    let fill = match theme.craft {
        ControlCraft::SeaGlass => p.surface_panel.with_alpha(0.92),
        ControlCraft::MoonlitGlass => p.surface_panel.with_alpha(0.96),
        ControlCraft::AnodizedAluminum => p.surface_panel,
        ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => p.surface_panel,
    };
    scene.push(Command::Rect {
        rect,
        radius: r,
        color: fill,
    });

    // Subtle top specular light catch across island top rim.
    let rim_alpha = match theme.craft {
        ControlCraft::SeaGlass => 0.14,
        ControlCraft::MoonlitGlass => 0.08,
        ControlCraft::AnodizedAluminum => 0.22,
        ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => 0.65,
    };
    if rect.width > r * 2.0 + 4.0 {
        scene.push(Command::Rect {
            rect: Rect::new(rect.x + r, rect.y + 0.5, rect.width - r * 2.0, 1.0),
            radius: 0.0,
            color: p.highlight.with_alpha(rim_alpha),
        });
    }

    let edge_alpha = if dark { 0.55 } else { 0.65 };
    scene.push(Command::Outline {
        rect,
        radius: r,
        width: 1.0,
        color: p.border_subtle.with_alpha(edge_alpha),
    });
}

/// Paints a tactile interactive pill / control button shaped by `theme.craft`.
pub fn tactile_pill(
    scene: &mut Scene,
    rect: Rect,
    radius: f32,
    active: bool,
    hovered: f32,
    theme: &Theme,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let p = &theme.palette;
    let dark = theme.is_dark();
    let r = theme.radius(radius);
    let hover = hovered.clamp(0.0, 1.0);

    let (top, bottom, border) = if active {
        match theme.craft {
            ControlCraft::SeaGlass => (
                p.accent_selection.with_alpha(0.28),
                p.accent_selection.with_alpha(0.16),
                p.accent_selection.with_alpha(0.70),
            ),
            ControlCraft::MoonlitGlass => (
                p.surface_active.mix(p.accent_selection, 0.18),
                p.surface_active,
                p.accent_selection.with_alpha(0.55),
            ),
            ControlCraft::AnodizedAluminum => (
                p.raised_top.mix(p.accent_selection, 0.20),
                p.raised_bottom.mix(p.accent_selection, 0.12),
                p.border_strong,
            ),
            ControlCraft::ArchitecturalPaper | ControlCraft::OrganicBotanical => {
                (p.accent_primary, p.accent_primary, p.accent_primary)
            }
        }
    } else {
        let base_top = p.raised_top.mix(p.surface_hover, hover * 0.65);
        let base_bot = p.raised_bottom.mix(p.surface_hover, hover * 0.55);
        let edge = p
            .border_subtle
            .mix(p.border_strong, hover * 0.65)
            .with_alpha(if dark { 0.65 } else { 0.78 });
        (base_top, base_bot, edge)
    };

    if !dark && !active {
        scene.push(Command::Shadow {
            rect,
            radius: r,
            blur: 3.0,
            spread: 0.0,
            offset: Point::new(0.0, 1.0),
            color: p.shadow.with_alpha(0.06),
        });
    }
    scene.push(Command::Gradient {
        rect,
        radius: r,
        top,
        bottom,
    });
    if rect.width > r * 2.0 + 2.0 {
        let catch_alpha = if active && !dark {
            0.16
        } else if dark {
            0.09
        } else {
            0.75
        };
        scene.push(Command::Rect {
            rect: Rect::new(rect.x + r, rect.y + 0.5, rect.width - r * 2.0, 1.0),
            radius: 0.0,
            color: p.highlight.with_alpha(catch_alpha),
        });
    }
    scene.push(Command::Outline {
        rect,
        radius: r,
        width: 1.0,
        color: border,
    });
}

/// Paints a D29 restrained translucent popover/card surface (CommandBar, Peek, ContextMenu),
/// automatically falling back to an opaque elevated surface under `reduced_transparency`.
pub fn frosted_surface(
    scene: &mut Scene,
    rect: Rect,
    radius: f32,
    theme: &Theme,
    reduced_transparency: bool,
) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let p = &theme.palette;
    let dark = theme.is_dark();
    let r = theme.radius(radius);

    scene.push(Command::Shadow {
        rect,
        radius: r,
        blur: if dark { 22.0 } else { 18.0 },
        spread: 0.0,
        offset: Point::new(0.0, 6.0),
        color: p.shadow.with_alpha(if dark { 0.55 } else { 0.14 }),
    });

    let allow_blur = theme.material.allow_glass_blur
        && !(reduced_transparency && theme.focus_guard.solid_popovers_on_reduced_transparency);
    let blur_radius = theme.material.effective_blur_radius();

    if allow_blur && blur_radius > 0.5 {
        scene.push(Command::PushRoundedClip { rect, radius: r });
        scene.push(Command::PushLayer {
            bounds: rect,
            opacity: 1.0,
            backdrop: Some(GfxBackdrop::Blur {
                radius: blur_radius.min(16.0),
            }),
        });
        scene.push(Command::Rect {
            rect,
            radius: r,
            color: p
                .surface_floating
                .with_alpha(if dark { 0.80 } else { 0.84 }),
        });
        scene.push(Command::PopLayer);
        scene.push(Command::PopClip);
    } else {
        scene.push(Command::Rect {
            rect,
            radius: r,
            color: p.surface_floating,
        });
    }

    if rect.width > r * 2.0 + 4.0 {
        scene.push(Command::Rect {
            rect: Rect::new(rect.x + r, rect.y + 0.5, rect.width - r * 2.0, 1.0),
            radius: 0.0,
            color: p.highlight.with_alpha(if dark { 0.14 } else { 0.80 }),
        });
    }
    scene.push(Command::Outline {
        rect,
        radius: r,
        width: 1.0,
        color: p.border_strong.with_alpha(if dark { 0.55 } else { 0.60 }),
    });
}
