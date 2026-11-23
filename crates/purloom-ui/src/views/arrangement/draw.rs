use purloom_gfx::{Color, Command, Point, Rect};

use crate::theme::{
    ACCENT_PLAYHEAD, BORDER_STRONG, BORDER_SUBTLE, GRID_BAR_LINE, GRID_LINE, LOOP_EDGE,
    LOOP_EDGE_OFF, LOOP_FILL, LOOP_FILL_OFF, LOOP_PREVIEW_EDGE_PX, PLAYHEAD_GLOW, PLAY_START_MARK,
    RULER_BACKGROUND, SHELL_BASE, SHELL_INSET, SURFACE_CANVAS, SURFACE_PANEL, TEXT_10, TEXT_11,
    TEXT_13, TEXT_DISABLED, TEXT_MUTED, TEXT_SECONDARY, TRACK_ROW_HEIGHT,
};
use crate::timeline::{RulerLevel, RulerMark};
use crate::{Align, Ui};

use super::frame::{bottom_line, fill, right_line, Frame};

const EMPTY_HINT: &str = "Drop audio files here or choose File > Import audio";
const MIN_STEP_PX: f64 = 12.0;
const NEAR_MARK_PX: f32 = 2.0;
const PLAY_START_GLYPH: &str = "\u{25BC}";

pub(super) fn backgrounds(ui: &mut Ui, f: &Frame) {
    let l = &f.layout;
    fill(ui, l.rows, SURFACE_CANVAS);
    fill(ui, l.corner, SHELL_BASE);
    fill(ui, l.headers, SURFACE_PANEL);
    fill(ui, l.ruler, RULER_BACKGROUND);
    fill(ui, l.loop_bar, SHELL_INSET);
    fill(ui, right_line(l.headers), BORDER_SUBTLE);
    fill(ui, bottom_line(l.ruler), BORDER_SUBTLE);
    fill(ui, bottom_line(l.loop_bar), BORDER_STRONG);
}

pub(super) fn empty_hint(ui: &mut Ui, f: &Frame) {
    if f.text {
        ui.twill(f.area);
        ui.label(f.area, EMPTY_HINT, TEXT_13, TEXT_MUTED, Align::Center);
    }
}

fn step_ticks(f: &Frame) -> Vec<i64> {
    let step = f.view.grid_step;
    if step <= 0 || step as f64 * f.scale < MIN_STEP_PX {
        return Vec::new();
    }
    let viewport = f.view.viewport;
    let (left, right) = (
        viewport.px_to_tick(0.0),
        viewport.px_to_tick(f64::from(f.area.width)),
    );
    let step = i128::from(step);
    let mut tick = (left.ceil() as i128 + step - 1).div_euclid(step) * step;
    let mut ticks = Vec::new();
    while tick as f64 <= right {
        ticks.push(tick as i64);
        tick += step;
    }
    ticks
}

pub(super) fn grid(ui: &mut Ui, f: &Frame, marks: &[RulerMark]) {
    let area = f.area;
    let mark_x: Vec<f32> = marks.iter().map(|mark| f.x(mark.tick)).collect();
    let mut lines: Vec<(f32, Color)> = marks
        .iter()
        .zip(&mark_x)
        .map(|(mark, &x)| {
            let color = if mark.level == RulerLevel::Bar {
                GRID_BAR_LINE
            } else {
                GRID_LINE
            };
            (x, color)
        })
        .collect();
    for tick in step_ticks(f) {
        let x = f.x(tick);
        let nearest = mark_x.partition_point(|&mark| mark < x - NEAR_MARK_PX);
        if !mark_x
            .get(nearest)
            .is_some_and(|&mark| mark < x + NEAR_MARK_PX)
        {
            lines.push((x, GRID_LINE));
        }
    }
    for (x, color) in lines {
        if let Some(x) = f.column(x) {
            fill(ui, Rect::new(x, area.y, 1.0, area.height), color);
        }
    }
    for index in f.tracks.clone() {
        let row = Rect::new(area.x, f.row_top(index), area.width, TRACK_ROW_HEIGHT);
        fill(ui, bottom_line(row).intersect(area), BORDER_SUBTLE);
    }
}

pub(super) fn ruler_band(ui: &mut Ui, f: &Frame, marks: &[RulerMark]) {
    let band = f.layout.ruler;
    for mark in marks {
        let Some(x) = f.column(f.x(mark.tick)) else {
            continue;
        };
        let (height, color) = match mark.level {
            RulerLevel::Bar => (band.height, TEXT_DISABLED),
            RulerLevel::Beat => ((band.height / 2.0).floor(), BORDER_STRONG),
            RulerLevel::Tick => ((band.height / 3.0).floor(), BORDER_STRONG),
        };
        let tick = Rect::new(x, band.bottom() - height, 1.0, height);
        fill(ui, tick.intersect(band), color);
        if let Some(text) = mark.label.as_ref().filter(|_| f.text) {
            let (scene, system) = ui.parts();
            let layout = system.layout(text, TEXT_10, None);
            if x + 4.0 + layout.width() <= f.area.right() {
                let at = Point::new(x + 3.0, band.y + 1.0);
                system.draw(scene, &layout, at, TEXT_SECONDARY);
            }
        }
    }
}

pub(super) fn loop_band(ui: &mut Ui, f: &Frame) {
    band(ui, f, f.view.loop_range, 1.0);
    band(ui, f, f.view.loop_preview, LOOP_PREVIEW_EDGE_PX);
}

fn band(ui: &mut Ui, f: &Frame, range: Option<(i64, i64)>, edge_px: f32) {
    let strip = f.layout.loop_bar;
    let Some((a, b)) = range else {
        return;
    };
    let (start, end) = (a.min(b), a.max(b));
    if start == end {
        return;
    }
    let (x0, x1) = (f.x(start).round(), f.x(end).round());
    let (fill_color, edge_color) = if f.view.loop_enabled {
        (LOOP_FILL, LOOP_EDGE)
    } else {
        (LOOP_FILL_OFF, LOOP_EDGE_OFF)
    };
    let timeline = Rect::new(f.area.x, strip.y, f.area.width, strip.height);
    fill(
        ui,
        Rect::new(x0, strip.y, x1 - x0, strip.height).intersect(timeline),
        fill_color,
    );
    for x in [x0, x1 - edge_px] {
        let edge = Rect::new(x, strip.y, edge_px, strip.height);
        fill(ui, edge.intersect(timeline), edge_color);
    }
}

fn vertical_line(
    ui: &mut Ui,
    f: &Frame,
    tick: i64,
    from: f32,
    to: f32,
    color: Color,
) -> Option<f32> {
    let x = f.column(f.x(tick))?;
    fill(ui, Rect::new(x, from, 1.0, to - from), color);
    Some(x)
}

pub(super) fn markers(ui: &mut Ui, f: &Frame, empty: bool) {
    let l = &f.layout;
    let bottom = if empty {
        l.loop_bar.bottom()
    } else {
        f.area.bottom()
    };
    let start = vertical_line(
        ui,
        f,
        f.view.play_start,
        l.ruler.bottom(),
        bottom,
        PLAY_START_MARK,
    );
    if let Some(x) = start.filter(|_| f.text) {
        let (scene, system) = ui.parts();
        let glyph = system.layout(PLAY_START_GLYPH, TEXT_11, None);
        let at = Point::new(
            (x + 0.5 - glyph.width() / 2.0).round(),
            l.ruler.bottom() - glyph.height() + 1.0,
        );
        system.draw(scene, &glyph, at, PLAY_START_MARK);
    }
    if let Some(tick) = f.view.playhead {
        let glow = f.column(f.x(tick) - 1.0);
        if let Some(x) = glow {
            let band = Rect::new(x, l.ruler.y, 3.0, bottom - l.ruler.y);
            fill(ui, band.intersect(f.area_with_ruler()), PLAYHEAD_GLOW);
        }
        let x = vertical_line(ui, f, tick, l.ruler.y, bottom, ACCENT_PLAYHEAD);
        if let Some(x) = x.filter(|_| f.text) {
            let head = [
                Point::new(x - 5.0, l.ruler.y),
                Point::new(x + 6.0, l.ruler.y),
                Point::new(x + 0.5, l.ruler.y + 8.0),
            ];
            ui.scene().push(Command::Polygon {
                points: head.to_vec(),
                color: ACCENT_PLAYHEAD,
            });
        }
    }
}
