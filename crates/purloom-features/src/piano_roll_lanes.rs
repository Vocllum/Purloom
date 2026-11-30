//! Bottom `音符表情` (Velocity stems) and `自动化` curve lanes for the Piano Roll editor.

use std::sync::Arc;

use purloom_gfx::{Color, Command, LineCapStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{radius, type_scale, TextAlign, PPQ};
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
    let sel_cnt = vm.midi_notes.iter().filter(|n| n.selected).count();
    let note_stats = format!("{} 个音符 · 已选 {}", vm.midi_notes.len(), sel_cnt);
    ctx.text.draw_label(
        &note_stats,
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
    let beat_w = ep.width / layout.clip_beats.max(1.0);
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
    let vel_notes: Vec<_> = if sel_cnt > 0 {
        vm.midi_notes.iter().filter(|n| n.selected).collect()
    } else {
        vm.midi_notes.iter().collect()
    };
    if !vel_notes.is_empty() {
        let vmin = vel_notes.iter().map(|n| n.velocity).min().unwrap_or(0);
        let vmax = vel_notes.iter().map(|n| n.velocity).max().unwrap_or(0);
        let vel_txt = if vmin == vmax {
            format!("力度 {vmin}")
        } else {
            format!("力度 {vmin}–{vmax}")
        };
        let pill_x = (ep.x + (layout.clip_beats * 0.25) * beat_w).min(ep.right() - 74.0);
        let pill = Rect::new(pill_x, ep.y, 72.0, 16.0);
        ctx.cmds.push(Command::Rect {
            rect: pill,
            radius: radius::CHIP,
            color: pal.select,
        });
        ctx.text.draw_label(
            &vel_txt,
            &type_scale::CAPTION_10,
            pill,
            TextAlign::Center,
            pal.on_primary,
            ctx.cmds,
        );
    }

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
    let tr = vm.selected_track();
    let auto_hdr = tr
        .map(|t| {
            if t.auto_label.is_empty() {
                "无自动化".to_owned()
            } else if t.auto_source.is_empty() {
                t.auto_label.clone()
            } else {
                format!("{} · {}", t.auto_label, t.auto_source)
            }
        })
        .unwrap_or_else(|| "无自动化".to_owned());
    ctx.text.draw_label(
        &auto_hdr,
        &type_scale::CAPTION_10,
        Rect::new(lo.right() - 180.0, hdr_y + 2.0, 170.0, 18.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    let auto_pts = tr.map(|t| &t.auto_points[..]).unwrap_or(&[]);
    let clip_start_tick = f64::from(layout.clip_start_beat) * PPQ;
    let clip_len_ticks = (f64::from(layout.clip_beats) * PPQ).max(1.0);
    if auto_pts.len() >= 2 {
        let mut pts_norm: Vec<(f32, f32)> = auto_pts
            .iter()
            .filter_map(|p| {
                let tx = ((p.tick - clip_start_tick) / clip_len_ticks) as f32;
                (0.0..=1.0).contains(&tx).then_some((tx, p.value.clamp(0.0, 1.0)))
            })
            .collect();
        if pts_norm.len() < 2 {
            let max_t = auto_pts.last().map_or(1.0, |p| p.tick).max(1.0);
            let min_t = auto_pts.first().map_or(0.0, |p| p.tick);
            let span = (max_t - min_t).max(1.0);
            pts_norm = auto_pts
                .iter()
                .map(|p| (((p.tick - min_t) / span) as f32, p.value.clamp(0.0, 1.0)))
                .collect();
        }
        let mut fill_p = PathData::new();
        let mut stroke_p = PathData::new();
        for (i, &(tx, ty)) in pts_norm.iter().enumerate() {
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
        if let Some(&(last_tx, _)) = pts_norm.last() {
            fill_p.line_to(Point::new(ap.x + last_tx * ap.width, ap.bottom()));
            fill_p.close();
        }
        ctx.cmds.push(Command::Path {
            path: Arc::new(fill_p),
            fill: Some(pal.select.with_alpha(0.24)),
            stroke: None,
        });
        let mut st = StrokeStyle::new(1.5, pal.select);
        st.cap = LineCapStyle::Round;
        ctx.cmds.push(Command::Path {
            path: Arc::new(stroke_p),
            fill: None,
            stroke: Some(st),
        });
        for &(tx, ty) in &pts_norm {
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
}
