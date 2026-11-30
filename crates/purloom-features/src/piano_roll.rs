//! Full Meadow-grade MIDI Piano Roll & MPE Editor (`02_edit_meadow.png`).

#[path = "piano_roll_lanes.rs"]
mod lanes;

use std::sync::Arc;

use purloom_gfx::{Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
    Workspace, ZLayer, PPQ,
};
use purloom_widgets::{
    draw_layout_edit_outline, draw_pill_button, draw_segmented_control, draw_sheet, PaintCtx,
    PillVariant, SegmentItem, WidgetState,
};

use crate::snapshot::{EditTool, ExprLaneKind, StudioViewModel};

pub const ID_PR_DRAW: WidgetId = WidgetId::named("pr.tool.draw");
pub const ID_PR_SELECT: WidgetId = WidgetId::named("pr.tool.select");
pub const ID_PR_SLICE: WidgetId = WidgetId::named("pr.tool.slice");
pub const ID_PR_GRID: WidgetId = WidgetId::named("pr.grid");
pub const ID_PR_NOTE_BASE: WidgetId = WidgetId::named("pr.note");
pub const ID_PR_EXPR_BASE: WidgetId = WidgetId::named("pr.expr");
pub const ID_PR_EXPR_STEM_BASE: WidgetId = WidgetId::named("pr.expr.stem");

const KEY_COL_W: f32 = 44.0;

#[derive(Clone, Debug)]
pub struct PianoRollLayout {
    pub upper_sheet: Rect,
    pub lower_sheet: Rect,
    pub tool_seg: Rect,
    pub tool_rects: [Rect; 3],
    pub grid_rect: Rect,
    pub pitch_min: i32,
    pub pitch_max: i32,
    pub clip_start_beat: f32,
    pub clip_beats: f32,
    pub note_rects: Vec<(u64, Rect)>,
    pub expr_list: Vec<(ExprLaneKind, Rect)>,
    pub expr_plot: Rect,
    pub expr_stems: Vec<(u64, Rect)>,
    pub auto_plot: Rect,
}

pub fn piano_roll_bounds(vm: &StudioViewModel) -> (i32, i32, f32, f32) {
    let (pitch_min, pitch_max) = if vm.midi_notes.is_empty() {
        (48, 72)
    } else {
        let lo = vm.midi_notes.iter().map(|n| n.pitch).min().unwrap_or(60).clamp(0, 127);
        let hi = vm.midi_notes.iter().map(|n| n.pitch).max().unwrap_or(60).clamp(0, 127);
        if (50..=74).contains(&lo) && (50..=74).contains(&hi) {
            (50, 74)
        } else {
            let span = (hi - lo + 4).clamp(24, 127);
            let center = (lo + hi) / 2;
            let p_min = (center - span / 2).clamp(0, 127 - span).min(lo);
            let p_max = (p_min + span).min(127).max(hi);
            (p_min, p_max)
        }
    };
    let clip_start_beat = vm
        .selected_clip()
        .map_or(0.0, |c| (c.start_tick / PPQ).max(0.0) as f32);
    let max_note_end = vm
        .midi_notes
        .iter()
        .map(|n| n.start_beat + n.len_beats)
        .fold(0.0_f32, f32::max);
    let clip_beats = vm
        .selected_clip()
        .map_or(16.0, |c| (c.length_ticks / PPQ).max(4.0) as f32)
        .max(max_note_end)
        .max(4.0);
    (pitch_min, pitch_max, clip_start_beat, clip_beats)
}

pub(crate) fn grid_pos_to_note(layout: &PianoRollLayout, pos: Point, snap_beats: f32) -> (i64, u8) {
    let beat_w = (layout.grid_rect.width / layout.clip_beats.max(1.0)).max(1.0);
    let raw_beat = ((pos.x - layout.grid_rect.x) / beat_w).clamp(0.0, layout.clip_beats);
    let snapped = (raw_beat / snap_beats.max(0.0625)).floor() * snap_beats.max(0.0625);
    let start_tick = (f64::from(snapped) * PPQ).round().max(0.0) as i64;
    let rows = (layout.pitch_max - layout.pitch_min + 1).max(1) as f32;
    let row_h = (layout.grid_rect.height / rows).max(1.0);
    let row_idx = ((pos.y - layout.grid_rect.y) / row_h).floor() as i32;
    let key = (layout.pitch_max - row_idx).clamp(0, 127) as u8;
    (start_tick, key)
}

pub fn layout_piano_roll(rect: Rect, vm: &StudioViewModel) -> PianoRollLayout {
    let gap = 8.0;
    let upper_h = (rect.height * 0.68).max(240.0);
    let upper_sheet = Rect::new(rect.x, rect.y, rect.width, upper_h);
    let lower_sheet = Rect::new(
        rect.x,
        upper_sheet.bottom() + gap,
        rect.width,
        (rect.height - upper_h - gap).max(140.0),
    );

    let tool_seg = Rect::new(upper_sheet.x + 10.0, upper_sheet.y + 8.0, 144.0, 24.0);
    let sw = (tool_seg.width - 4.0) / 3.0;
    let tool_rects = [
        Rect::new(tool_seg.x + 2.0, tool_seg.y + 2.0, sw, 20.0),
        Rect::new(tool_seg.x + 2.0 + sw, tool_seg.y + 2.0, sw, 20.0),
        Rect::new(tool_seg.x + 2.0 + sw * 2.0, tool_seg.y + 2.0, sw, 20.0),
    ];

    let grid_top = upper_sheet.y + 88.0;
    let grid_rect = Rect::new(
        upper_sheet.x + KEY_COL_W,
        grid_top,
        (upper_sheet.width - KEY_COL_W - 8.0).max(60.0),
        (upper_sheet.bottom() - grid_top - 12.0).max(80.0),
    );
    let (pitch_min, pitch_max, clip_start_beat, clip_beats) = piano_roll_bounds(vm);
    let rows = (pitch_max - pitch_min + 1).max(1) as f32;
    let row_h = (grid_rect.height / rows).max(1.0);
    let beat_w = grid_rect.width / clip_beats.max(1.0);
    let note_pad = if row_h >= 6.0 { 1.0 } else { 0.0 };
    let note_h = if row_h >= 6.0 {
        (row_h - 2.0).max(4.0)
    } else {
        (row_h - 0.5).max(1.0).min(row_h.max(1.0))
    };
    let mut note_rects = Vec::with_capacity(vm.midi_notes.len());
    for note in &vm.midi_notes {
        if !(pitch_min..=pitch_max).contains(&note.pitch) {
            continue;
        }
        let nr = Rect::new(
            grid_rect.x + note.start_beat * beat_w,
            grid_rect.y + (pitch_max - note.pitch) as f32 * row_h + note_pad,
            (note.len_beats * beat_w).max(6.0),
            note_h,
        );
        note_rects.push((note.id, nr));
    }

    let expr_h = (lower_sheet.height * 0.62).max(84.0);
    let kinds = [
        ExprLaneKind::Velocity,
        ExprLaneKind::Chance,
        ExprLaneKind::Gain,
        ExprLaneKind::Pan,
        ExprLaneKind::Timbre,
        ExprLaneKind::Pressure,
        ExprLaneKind::Pitch,
    ];
    let item_h = ((expr_h - 28.0) / kinds.len() as f32).clamp(13.0, 20.0);
    let expr_list = kinds
        .iter()
        .enumerate()
        .map(|(i, &k)| {
            (
                k,
                Rect::new(
                    lower_sheet.x + 8.0,
                    lower_sheet.y + 26.0 + i as f32 * item_h,
                    54.0,
                    item_h,
                ),
            )
        })
        .collect();
    let expr_plot = Rect::new(
        lower_sheet.x + 68.0,
        lower_sheet.y + 26.0,
        (lower_sheet.width - 78.0).max(40.0),
        (expr_h - 32.0).max(40.0),
    );
    let expr_beat_w = expr_plot.width / clip_beats.max(1.0);
    let mut expr_stems = Vec::with_capacity(vm.midi_notes.len());
    for sel_pass in [false, true] {
        for n in vm.midi_notes.iter().filter(|n| n.selected == sel_pass) {
            let sx = expr_plot.x + n.start_beat * expr_beat_w + 3.0;
            expr_stems.push((n.id, Rect::new(sx - 4.0, expr_plot.y, 8.0, expr_plot.height)));
        }
    }
    let auto_top = lower_sheet.y + expr_h + 22.0;
    let auto_plot = Rect::new(
        lower_sheet.x + 68.0,
        auto_top,
        (lower_sheet.width - 78.0).max(40.0),
        (lower_sheet.bottom() - auto_top - 6.0).max(28.0),
    );

    PianoRollLayout {
        upper_sheet,
        lower_sheet,
        tool_seg,
        tool_rects,
        grid_rect,
        pitch_min,
        pitch_max,
        clip_start_beat,
        clip_beats,
        note_rects,
        expr_list,
        expr_plot,
        expr_stems,
        auto_plot,
    }
}

pub fn register_piano_roll_hits(layout: &PianoRollLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_PR_DRAW, layout.tool_rects[0]),
        (ID_PR_SELECT, layout.tool_rects[1]),
        (ID_PR_SLICE, layout.tool_rects[2]),
    ] {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.push_clip(layout.grid_rect);
    hits.add(
        HitRegion::new(
            ID_PR_GRID,
            layout.grid_rect,
            Sense::CLICK | Sense::DRAG | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Crosshair),
    );
    for &(nid, nr) in &layout.note_rects {
        hits.add(
            HitRegion::new(
                ID_PR_NOTE_BASE.child(nid),
                nr,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Grab),
        );
    }
    hits.pop_clip();
    for (idx, &(_, er)) in layout.expr_list.iter().enumerate() {
        hits.add(
            HitRegion::new(ID_PR_EXPR_BASE.child(idx as u64), er, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.push_clip(layout.expr_plot);
    for &(nid, sr) in &layout.expr_stems {
        hits.add(
            HitRegion::new(
                ID_PR_EXPR_STEM_BASE.child(nid),
                sr,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs)
            .slop(3.0),
        );
    }
    hits.pop_clip();
}

pub fn paint_piano_roll(
    ctx: &mut PaintCtx<'_>,
    layout: &PianoRollLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    let track_color = vm.track_color(vm.selected_track_id, ctx.theme);
    let up = layout.upper_sheet;
    draw_sheet(
        up,
        radius::SHEET,
        Some(pal.canvas),
        pal,
        ctx.craft,
        ctx.cmds,
    );
    if ws.layout_edit_mode {
        draw_layout_edit_outline(up.inflate(-3.0), radius::SHEET - 2.0, pal, ctx.cmds);
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect: up,
        radius: radius::SHEET,
    });

    let tb = Rect::new(up.x, up.y, up.width, 40.0);
    ctx.cmds.push(Command::Rect {
        rect: tb,
        radius: 0.0,
        color: pal.sheet,
    });
    let active_tool = match vm.edit_tool {
        EditTool::Draw => 0,
        EditTool::Pointer => 1,
        EditTool::Slice => 2,
    };
    let _ = draw_segmented_control(
        ctx,
        layout.tool_seg,
        &[
            SegmentItem::text("绘制"),
            SegmentItem::text("选择"),
            SegmentItem::text("切片"),
        ],
        active_tool,
        None,
        None,
        false,
    );
    let mut tx = layout.tool_seg.right() + 12.0;
    let ty = tb.center().y - 11.0;
    let snap_txt = format!("吸附 {}", vm.snap_label);
    ctx.text.draw_label(
        &snap_txt,
        &type_scale::SMALL_10_5,
        Rect::new(tx, tb.y, 58.0, tb.height),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    tx += 64.0;
    let scale_txt = if vm.key_signature.is_empty() {
        "音阶 未设".to_owned()
    } else {
        format!("音阶 {}", vm.key_signature)
    };
    draw_pill_button(
        ctx,
        Rect::new(tx, ty, 78.0, 22.0),
        Some(&scale_txt),
        None,
        PillVariant::Tinted(pal.select),
        WidgetState::NORMAL.active(!vm.key_signature.is_empty()),
    );
    tx += 86.0;
    for (lbl, active) in [
        ("折叠", true),
        ("幽灵音符", false),
        ("表情", true),
        ("跟随", vm.follow_playhead),
        ("试听", false),
    ] {
        let w = if lbl.len() > 6 { 64.0 } else { 46.0 };
        draw_pill_button(
            ctx,
            Rect::new(tx, ty, w, 22.0),
            Some(lbl),
            None,
            if active {
                PillVariant::Tinted(pal.select)
            } else {
                PillVariant::Ghost
            },
            WidgetState::NORMAL.active(active),
        );
        tx += w + 4.0;
    }
    let bar_ticks = vm.bar_ticks();
    let clip_banner = if let Some(c) = vm.selected_clip() {
        let s_bar = (c.start_tick / bar_ticks).floor() as u32 + 1;
        let e_bar = ((c.start_tick + c.length_ticks) / bar_ticks)
            .ceil()
            .max(f64::from(s_bar)) as u32;
        format!("• {} · {}–{} 小节", c.title, s_bar, e_bar)
    } else {
        "未选择 MIDI 片段".to_owned()
    };
    ctx.text.draw_label(
        &clip_banner,
        &type_scale::SMALL_10_5,
        Rect::new(up.right() - 196.0, tb.y, 184.0, tb.height),
        TextAlign::End,
        pal.sub,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Line {
        from: Point::new(up.x, tb.bottom() - 0.5),
        to: Point::new(up.right(), tb.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });

    let g = layout.grid_rect;
    let ruler_y = tb.bottom();
    let beat_w = g.width / layout.clip_beats.max(1.0);
    let beat_q = (vm.beat_ticks() / PPQ) as f32;
    let bar_q = (bar_ticks / PPQ) as f32;
    let start_bar = (layout.clip_start_beat / bar_q).floor() as u32 + 1;
    let num_bars = (layout.clip_beats / bar_q).ceil().max(1.0) as u32;
    for bar in 0..num_bars {
        let bx = g.x + bar as f32 * bar_q * beat_w;
        let lbl = format!("{}", start_bar + bar);
        ctx.text.draw_label(
            &lbl,
            &type_scale::MONO_10_5,
            Rect::new(bx + 4.0, ruler_y + 2.0, 28.0, 18.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }
    let chord_y = ruler_y + 22.0;
    ctx.text.draw_label(
        "和弦",
        &type_scale::CAPTION_10,
        Rect::new(up.x + 8.0, chord_y, KEY_COL_W - 12.0, 24.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    for ch in &vm.chords {
        let cr = Rect::new(
            g.x + ch.start_beat * beat_w + 2.0,
            chord_y + 2.0,
            ch.len_beats * beat_w - 6.0,
            20.0,
        );
        ctx.cmds.push(Command::RoundedRect {
            rect: cr,
            radii: [radius::CHIP; 4],
            fill: pal.sheet_2,
            border_width: 1.0,
            border_color: pal.line,
        });
        let label = format!("{}  {}", ch.name, ch.roman);
        ctx.text.draw_label(
            &label,
            &type_scale::LABEL_12,
            cr.inflate_xy(-8.0, 0.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }

    let rows = (layout.pitch_max - layout.pitch_min + 1).max(1) as f32;
    let row_h = (g.height / rows).max(1.0);
    for p in (layout.pitch_min..=layout.pitch_max).rev() {
        let y = g.y + (layout.pitch_max - p) as f32 * row_h;
        if matches!(p.rem_euclid(12), 1 | 3 | 6 | 8 | 10) {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(g.x, y, g.width, row_h),
                radius: 0.0,
                color: pal.sheet_2.with_alpha(0.45),
            });
        }
        ctx.cmds.push(Command::Line {
            from: Point::new(up.x, y),
            to: Point::new(g.right(), y),
            width: 0.75,
            color: pal.line.with_alpha(0.55),
        });
        let show_label = if row_h >= 11.0 {
            true
        } else if row_h * 12.0 >= 11.0 {
            p.rem_euclid(12) == 0
        } else {
            p.rem_euclid(24) == 0
        };
        if show_label {
            if let Some(name) = pitch_label(p) {
                ctx.text.draw_label(
                    &name,
                    &type_scale::CAPTION_10,
                    Rect::new(up.x + 8.0, y, KEY_COL_W - 14.0, row_h.max(12.0)),
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
            }
        }
    }
    let total_beats = (layout.clip_beats / beat_q).ceil().max(1.0) as i32;
    let meter_i = i32::from(vm.meter_num.max(1));
    for b in 0..=total_beats {
        let bx = g.x + b as f32 * beat_q * beat_w;
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, g.y),
            to: Point::new(bx, g.bottom()),
            width: if b % meter_i == 0 { 1.0 } else { 0.75 },
            color: if b % meter_i == 0 {
                pal.line_strong.with_alpha(0.65)
            } else {
                pal.line.with_alpha(0.4)
            },
        });
    }

    for &(nid, nr) in &layout.note_rects {
        if let Some(note) = vm.midi_notes.iter().find(|n| n.id == nid) {
            let fill = if input.hovered() == Some(ID_PR_NOTE_BASE.child(nid)) {
                track_color.mix(pal.raised, 0.14)
            } else {
                track_color
            };
            ctx.cmds.push(Command::RoundedRect {
                rect: nr,
                radii: [3.0; 4],
                fill,
                border_width: if note.selected { 1.5 } else { 0.75 },
                border_color: if note.selected {
                    pal.select
                } else {
                    track_color.mix(pal.ink, 0.25)
                },
            });
            if note.selected && note.mpe_curve.len() >= 2 {
                let mut path = PathData::new();
                for (i, &(tn, off)) in note.mpe_curve.iter().enumerate() {
                    let pt = Point::new(
                        nr.x + 3.0 + tn * (nr.width - 6.0).max(2.0),
                        nr.center().y - off * nr.height * 0.9,
                    );
                    if i == 0 {
                        path.move_to(pt);
                    } else {
                        path.line_to(pt);
                    }
                }
                let mut st = StrokeStyle::new(1.5, pal.select);
                st.cap = LineCapStyle::Round;
                st.join = LineJoinStyle::Round;
                ctx.cmds.push(Command::Path {
                    path: Arc::new(path),
                    fill: None,
                    stroke: Some(st),
                });
            }
        }
    }

    let ph_beats = (vm.playhead_tick / PPQ) as f32 - layout.clip_start_beat;
    if ph_beats >= 0.0 && ph_beats <= layout.clip_beats {
        let ph_x = g.x + ph_beats * beat_w;
        ctx.cmds.push(Command::Line {
            from: Point::new(ph_x, ruler_y + 16.0),
            to: Point::new(ph_x, g.bottom()),
            width: 1.5,
            color: pal.playhead,
        });
    }
    ctx.cmds.push(Command::PopClip);

    let lo = layout.lower_sheet;
    draw_sheet(
        lo,
        radius::SHEET,
        Some(pal.canvas),
        pal,
        ctx.craft,
        ctx.cmds,
    );
    ctx.cmds.push(Command::PushRoundedClip {
        rect: lo,
        radius: radius::SHEET,
    });
    lanes::paint_expression_and_automation(ctx, layout, vm, track_color);
    ctx.cmds.push(Command::PopClip);
}

pub(crate) fn pitch_label(pitch: i32) -> Option<String> {
    let octave = pitch.div_euclid(12) - 1;
    let name = match pitch.rem_euclid(12) {
        0 => "C",
        2 => "D",
        4 => "E",
        5 => "F",
        7 => "G",
        9 => "A",
        10 => "B\u{266D}",
        11 => "B",
        _ => return None,
    };
    Some(format!("{name}{octave}"))
}
