//! Bottom `音符表情` (Velocity stems) and `自动化` curve lanes for the Piano Roll editor.

use std::sync::Arc;

use purloom_gfx::{Color, Command, LineCapStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{radius, type_scale, TextAlign};
use purloom_widgets::PaintCtx;

use crate::piano_roll::PianoRollLayout;
use crate::snapshot::{ExprLaneKind, StudioViewModel};

pub(crate) fn paint_expression_and_automation(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    track_color: Color,
) {
    let pal = ctx.palette;
    let lo = layout.lower_sheet;
    ctx.text.draw_label(
        "⌄ 音符表情",
        &type_scale::LABEL_12,
        Rect::new(lo.x + 10.0, lo.y + 4.0, 120.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "40 个音符 · 已选 4",
        &type_scale::CAPTION_10,
        Rect::new(lo.right() - 150.0, lo.y + 4.0, 140.0, 18.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    for &(kind, er) in &layout.expr_list {
        let active = vm.expr_lane == kind;
        if active {
            ctx.cmds.push(Command::RoundedRect {
                rect: er,
                radii: [radius::CHIP; 4],
                fill: pal.raised,
                border_width: 1.0,
                border_color: pal.line,
            });
        }
        let lbl = match kind {
            ExprLaneKind::Velocity => "Velocity",
            ExprLaneKind::Chance => "Chance",
            ExprLaneKind::Gain => "Gain",
            ExprLaneKind::Pan => "Pan",
            ExprLaneKind::Timbre => "Timbre",
            ExprLaneKind::Pressure => "Pressure",
            ExprLaneKind::Pitch => "Pitch",
        };
        ctx.text.draw_label(
            lbl,
            &type_scale::CAPTION_10,
            er.inflate_xy(-4.0, 0.0),
            TextAlign::Start,
            if active { pal.ink } else { pal.muted },
            ctx.cmds,
        );
    }

    let ep = layout.expr_plot;
    let beat_w = ep.width / 32.0;
    for note in &vm.midi_notes {
        let sx = ep.x + note.start_beat * beat_w + 3.0;
        let norm = (f32::from(note.velocity) / 127.0).clamp(0.15, 0.96);
        let sy = ep.bottom() - norm * (ep.height - 14.0);
        let col = if note.selected {
            pal.select
        } else {
            track_color
        };
        ctx.cmds.push(Command::Line {
            from: Point::new(sx, ep.bottom()),
            to: Point::new(sx, sy),
            width: if note.selected { 1.75 } else { 1.25 },
            color: col,
        });
        ctx.cmds.push(Command::Circle {
            center: Point::new(sx, sy),
            radius: 2.5,
            color: col,
        });
    }
    let pill = Rect::new(ep.x + 8.0 * beat_w, ep.y, 72.0, 16.0);
    ctx.cmds.push(Command::Rect {
        rect: pill,
        radius: radius::CHIP,
        color: pal.select,
    });
    ctx.text.draw_label(
        "力度 89–102",
        &type_scale::CAPTION_10,
        pill,
        TextAlign::Center,
        pal.on_primary,
        ctx.cmds,
    );

    let ap = layout.auto_plot;
    let hdr_y = ap.y - 20.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(lo.x, hdr_y),
        to: Point::new(lo.right(), hdr_y),
        width: 1.0,
        color: pal.line,
    });
    ctx.text.draw_label(
        "⌄ 自动化",
        &type_scale::LABEL_12,
        Rect::new(lo.x + 10.0, hdr_y + 2.0, 100.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "Ladder 24 › Cutoff",
        &type_scale::CAPTION_10,
        Rect::new(lo.right() - 150.0, hdr_y + 2.0, 140.0, 18.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    let pts = [
        (0.0_f32, 0.25),
        (0.28, 0.42),
        (0.50, 0.85),
        (0.74, 0.82),
        (1.0, 0.60),
    ];
    let mut fill_p = PathData::new();
    let mut stroke_p = PathData::new();
    for (i, &(tx, ty)) in pts.iter().enumerate() {
        let p = Point::new(ap.x + tx * ap.width, ap.bottom() - ty * ap.height);
        if i == 0 {
            stroke_p.move_to(p);
            fill_p.move_to(Point::new(p.x, ap.bottom()));
            fill_p.line_to(p);
        } else {
            stroke_p.line_to(p);
            fill_p.line_to(p);
        }
    }
    fill_p.line_to(Point::new(ap.right(), ap.bottom()));
    fill_p.close();
    ctx.cmds.push(Command::Path {
        path: Arc::new(fill_p),
        fill: Some(pal.select.with_alpha(0.92)),
        stroke: None,
    });
    let mut st = StrokeStyle::new(1.5, pal.select);
    st.cap = LineCapStyle::Round;
    ctx.cmds.push(Command::Path {
        path: Arc::new(stroke_p),
        fill: None,
        stroke: Some(st),
    });
    for &(tx, ty) in &pts[1..4] {
        let p = Point::new(ap.x + tx * ap.width, ap.bottom() - ty * ap.height);
        ctx.cmds.push(Command::Circle {
            center: p,
            radius: 3.0,
            color: pal.raised,
        });
        ctx.cmds.push(Command::Arc {
            center: p,
            radius: 3.0,
            start: 0.0,
            sweep: std::f32::consts::TAU,
            width: 1.5,
            color: pal.select,
        });
    }
}
