use purloom_gfx::{Command, Point, Rect};

use crate::paint::{pixel_loader_colored, pixel_loader_size, stitch};
use crate::theme::{
    BASELINE_ALPHA, CLIP_FILL_MIX, CLIP_INSET, CLIP_NAME_HEIGHT, DIMMED_ALPHA, HATCH_SPACING,
    MIN_CLIP_LABEL_PX, SPACE_1, SPACE_2, TEXT_11, THREAD_PERIOD, WAVE_MIX,
};
use crate::Ui;

use super::frame::{fill, one_line, Frame};
use super::model::{ArrangementOutput, ClipLook, ClipView, NotesLook, WaveLook};
use super::overlap::{is_drawn, Overlaps};

use super::gesture::Shown;

const MISSING_SUFFIX: &str = " (missing)";
const MIN_HATCH_PX: f32 = 2.0;
const SELECTED_BORDER: f32 = 2.0;

type Run = (i64, i64, f32, f32);

pub(super) fn border(ui: &mut Ui, rect: Rect, bounds: Rect, width: f32, color: purloom_gfx::Color) {
    let edges = [
        Rect::new(rect.x, rect.y, rect.width, width),
        Rect::new(rect.x, rect.bottom() - width, rect.width, width),
        Rect::new(rect.x, rect.y, width, rect.height),
        Rect::new(rect.right() - width, rect.y, width, rect.height),
    ];
    for edge in edges {
        fill(ui, edge.intersect(bounds), color);
    }
}

fn tone(color: purloom_gfx::Color, dimmed: bool) -> purloom_gfx::Color {
    if dimmed {
        color.with_alpha(color.a * DIMMED_ALPHA)
    } else {
        color
    }
}

pub(super) fn span(f: &Frame, track: usize, start: i64, end: i64) -> Rect {
    let left = f.x(start).round();
    let right = f.x(end).round().max(left + 1.0);
    let height = (f.row_height(track) - 2.0 * CLIP_INSET).max(1.0);
    Rect::new(left, f.row_top(track) + CLIP_INSET, right - left, height)
}

fn unit(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(-1.0, 1.0)
    }
}

fn wave(ui: &mut Ui, f: &Frame, clip: &ClipView, rect: Rect, color: purloom_gfx::Color) {
    let inner = Rect::new(
        rect.x + 1.0,
        rect.y + CLIP_NAME_HEIGHT,
        (rect.width - 2.0).max(0.0),
        (rect.height - CLIP_NAME_HEIGHT - 1.0).max(0.0),
    );
    let (mid, half) = (inner.y + inner.height / 2.0, inner.height / 2.0);
    let area = f.area;
    match &clip.wave {
        WaveLook::Absent => {}
        WaveLook::Notes(look) => note_marks(ui, f, inner, look, color),
        WaveLook::Loading => {
            let line = Rect::new(inner.x, mid.round(), inner.width, 1.0);
            fill(
                ui,
                line.intersect(area),
                color.with_alpha(BASELINE_ALPHA * color.a),
            );
            let side = pixel_loader_size();
            let spot = Rect::new(inner.x + SPACE_2, (mid - side / 2.0).round(), side, side);
            if inner.width >= side + 2.0 * SPACE_2 && spot == spot.intersect(area) {
                let p = ui.theme().palette;
                let seconds = ui.now();
                pixel_loader_colored(
                    ui.scene(),
                    Point::new(spot.x, spot.y),
                    seconds,
                    p.pixel_on,
                    p.pixel_off,
                );
            }
        }
        WaveLook::Columns { first, values } => {
            let first = i64::from(*first);
            let from = ((inner.x - area.x).ceil() as i64).max(0).max(first);
            let to = ((inner.right() - area.x).floor() as i64)
                .min(area.width.floor() as i64)
                .min(first + values.len() as i64);
            let flush = |ui: &mut Ui, run: Option<Run>| {
                if let Some((start, end, top, bottom)) = run {
                    let bar = Rect::new(
                        area.x + start as f32,
                        top,
                        (end - start) as f32,
                        bottom - top,
                    );
                    fill(ui, bar.intersect(area), color);
                }
            };
            let mut run: Option<Run> = None;
            for column in from..to {
                let Some((min, max)) = values[(column - first) as usize] else {
                    flush(ui, run.take());
                    continue;
                };
                let (low, high) = (unit(min).min(unit(max)), unit(min).max(unit(max)));
                let top = (mid - high * half).round();
                let bottom = (mid - low * half).round().max(top + 1.0);
                run = match run.take() {
                    Some((start, end, t, b)) if end == column && t == top && b == bottom => {
                        Some((start, column + 1, t, b))
                    }
                    previous => {
                        flush(ui, previous);
                        Some((column, column + 1, top, bottom))
                    }
                };
            }
            flush(ui, run);
            thread_light(ui, area, (from, to, first), (mid, half), values);
        }
    }
}

fn note_marks(ui: &mut Ui, f: &Frame, inner: Rect, look: &NotesLook, color: purloom_gfx::Color) {
    let Some(low) = look.marks.iter().map(|mark| mark.key).min() else {
        return;
    };
    let high = look.marks.iter().map(|mark| mark.key).max().unwrap_or(low);
    let span = f32::from(high - low) + 1.0;
    let step = inner.height / span;
    let height = step.clamp(1.0, 4.0).floor().max(1.0);
    let area = f.area.intersect(inner);
    for mark in &look.marks {
        let left = f.x(mark.start).round();
        let right = f.x(mark.end).round().max(left + 1.0);
        if right < area.x || left > area.right() {
            continue;
        }
        let top = inner.y + (f32::from(high - mark.key) * step).floor() + (step - height) / 2.0;
        let bar = Rect::new(left, top.round(), right - left, height);
        fill(ui, bar.intersect(area), color);
    }
}

fn thread_light(
    ui: &mut Ui,
    area: Rect,
    (from, to, first): (i64, i64, i64),
    (mid, half): (f32, f32),
    values: &[Option<(f32, f32)>],
) {
    let light = ui.theme().palette.thread_light;
    let period = THREAD_PERIOD as i64;
    let mut column = from + (period - from.rem_euclid(period)).rem_euclid(period);
    while column < to {
        if let Some((min, max)) = values[(column - first) as usize] {
            let (low, high) = (unit(min).min(unit(max)), unit(min).max(unit(max)));
            let top = (mid - high * half).round();
            let bottom = (mid - low * half).round().max(top + 1.0);
            let bar = Rect::new(area.x + column as f32, top, 1.0, bottom - top);
            fill(ui, bar.intersect(area), light);
        }
        column += period;
    }
}

fn label(ui: &mut Ui, f: &Frame, clip: &ClipView, rect: Rect, visible: Rect) {
    let ink = tone(ui.theme().palette.text_primary, clip.dimmed);
    if visible.width < MIN_CLIP_LABEL_PX || !f.text {
        return;
    }
    let name = one_line(&clip.name);
    let text = match clip.look {
        ClipLook::Normal => name,
        ClipLook::Missing => format!("{name}{MISSING_SUFFIX}"),
    };
    let (scene, system) = ui.parts();
    let layout = system.truncated(&text, TEXT_11, visible.width - 2.0 * SPACE_1);
    let y = rect.y + 1.0;
    if y >= f.area.y && y + layout.height() <= f.area.bottom() {
        let at = Point::new((visible.x + SPACE_1).round(), y.round());
        system.draw(scene, &layout, at, ink);
    }
}

pub(super) fn draw(
    ui: &mut Ui,
    f: &Frame,
    overlaps: &Overlaps,
    output: &mut ArrangementOutput,
    shown: &mut Vec<Shown>,
) {
    let p = ui.theme().palette;
    for clip in &f.view.clips {
        if !is_drawn(clip, f.view.tracks.len()) || !f.tracks.contains(&clip.track) {
            continue;
        }
        let color = f.view.tracks[clip.track].color;
        let rect = span(f, clip.track, clip.start, clip.end);
        let visible = rect.intersect(f.area);
        if visible.width <= 0.0 || visible.height <= 0.0 {
            continue;
        }
        let (body, edge) = match clip.look {
            ClipLook::Normal => (p.shell_base.mix(color, CLIP_FILL_MIX), color),
            ClipLook::Missing => (p.missing_fill, p.text_disabled),
        };
        fill(ui, visible, tone(body, clip.dimmed));
        if clip.look == ClipLook::Normal {
            let ink = color.mix(p.text_primary, WAVE_MIX);
            wave(ui, f, clip, rect, tone(ink, clip.dimmed));
        }
        if clip.selected {
            let outline = tone(p.accent_selection, clip.dimmed);
            border(ui, rect, f.area, SELECTED_BORDER, outline);
            if !clip.dimmed {
                stitch(ui.scene(), rect, visible, p.stitch_line);
            }
        } else {
            border(ui, rect, f.area, 1.0, tone(edge, clip.dimmed));
        }
        label(ui, f, clip, rect, visible);
        output.clips.push((clip.id, rect));
        shown.push(Shown {
            id: clip.id,
            track: clip.track,
            rect,
            visible,
        });
    }
    for &(track, start, end) in &overlaps.spans {
        if !f.tracks.contains(&track) {
            continue;
        }
        let (left, right) = (f.x(start).round(), f.x(end).round());
        let row = Rect::new(
            left,
            f.row_top(track) + CLIP_INSET,
            right - left,
            (f.row_height(track) - 2.0 * CLIP_INSET).max(1.0),
        );
        hatch(ui, row.intersect(f.area));
    }
}

fn hatch(ui: &mut Ui, span: Rect) {
    if span.width < MIN_HATCH_PX || span.height <= 0.0 {
        return;
    }
    let color = ui.theme().palette.hatch_line;
    ui.push_clip(span);
    let lines = ((span.width + span.height) / HATCH_SPACING).ceil() as usize + 1;
    for index in 0..lines {
        let x = span.x - span.height + index as f32 * HATCH_SPACING;
        ui.scene().push(Command::Line {
            from: Point::new(x, span.bottom()),
            to: Point::new(x + span.height, span.y),
            width: 1.0,
            color,
        });
    }
    ui.pop_clip();
}
