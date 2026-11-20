use purloom_gfx::{Color, Command, Point, Rect, Scene};

use crate::layout::inset;
use crate::theme::{
    BORDER_SUBTLE, HIGHLIGHT, PIXEL_GAP, PIXEL_OFF, PIXEL_ON, PIXEL_SIZE, RADIUS_CONTROL, SHADOW,
    STITCH_DASH, STITCH_GAP, STITCH_WIDTH, TWILL_RIB, TWILL_SPACING, TWILL_WIDTH,
};
use crate::Ui;

const MAX_TWILL_RIBS: usize = 1024;
const MAX_DASHES_PER_SIDE: usize = 4096;

const SHADOW_REACH: f32 = 1.2;

/// Warm translucent rounded rectangles that fade outwards, lifted `lift` below `rect`.
pub(crate) fn soft_shadow(
    scene: &mut Scene,
    rect: Rect,
    radius: f32,
    lift: f32,
    layers: u32,
    strength: f32,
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
            color: SHADOW.with_alpha(alpha),
        });
    }
}

/// A paper tab: a faint shadow, a vertical gradient, a lit top edge and a hairline border.
pub(crate) fn raised(scene: &mut Scene, rect: Rect, top: Color, bottom: Color) {
    soft_shadow(scene, rect, RADIUS_CONTROL, 1.0, 1, 0.18);
    scene.push(Command::Gradient {
        rect,
        radius: RADIUS_CONTROL,
        top,
        bottom,
    });
    let edge = Rect::new(rect.x, rect.y + 1.0, rect.width, 1.0);
    scene.push(Command::Rect {
        rect: inset(edge, RADIUS_CONTROL, 0.0),
        radius: 0.0,
        color: HIGHLIGHT.with_alpha(0.8),
    });
    scene.push(Command::Outline {
        rect,
        radius: RADIUS_CONTROL,
        width: 1.0,
        color: BORDER_SUBTLE,
    });
}

fn dash(scene: &mut Scene, from: Point, to: Point, color: Color) {
    scene.push(Command::Line {
        from,
        to,
        width: STITCH_WIDTH,
        color,
    });
}

/// A running stitch just inside `rect`; dashes are cut to `visible`, caps included.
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

/// Nine small squares; a diagonal wave of the accent colour runs through them with `seconds`.
pub(crate) fn pixel_loader(scene: &mut Scene, origin: Point, seconds: f64) {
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
                color: PIXEL_OFF.mix(PIXEL_ON, level),
            });
        }
    }
}

pub(crate) fn pixel_loader_size() -> f32 {
    3.0 * PIXEL_SIZE + 2.0 * PIXEL_GAP
}

/// An arc from `start` by `sweep` radians with an arrowhead at its far end.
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

/// An open circle with an arrowhead at its clockwise end, the sign of a repeating range.
pub(crate) fn loop_arrow(scene: &mut Scene, center: Point, side: f32, width: f32, color: Color) {
    let (start, sweep) = (-0.35 * std::f32::consts::PI, 1.5 * std::f32::consts::PI);
    arrow_arc(scene, center, side, width, color, (start, sweep));
}

/// A half circle that ends in a head pointing down at its left end: step back.
pub(crate) fn undo_arrow(scene: &mut Scene, center: Point, side: f32, width: f32, color: Color) {
    let pi = std::f32::consts::PI;
    arrow_arc(scene, center, side, width, color, (0.2 * pi, -1.2 * pi));
}

/// The mirror image of `undo_arrow`: step forward.
pub(crate) fn redo_arrow(scene: &mut Scene, center: Point, side: f32, width: f32, color: Color) {
    let pi = std::f32::consts::PI;
    arrow_arc(scene, center, side, width, color, (0.8 * pi, 1.2 * pi));
}

impl Ui {
    /// Diagonal ribs like the surface of a twill weave, for empty and waiting surfaces.
    pub(crate) fn twill(&mut self, area: Rect) {
        if area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        self.push_clip(area);
        let ribs = ((area.width + area.height) / TWILL_SPACING).ceil() as usize + 1;
        for rib in 0..ribs.min(MAX_TWILL_RIBS) {
            let x = area.x - area.height + rib as f32 * TWILL_SPACING;
            self.scene().push(Command::Line {
                from: Point::new(x, area.bottom()),
                to: Point::new(x + area.height, area.y),
                width: TWILL_WIDTH,
                color: TWILL_RIB,
            });
        }
        self.pop_clip();
    }
}
