//! Track rows, inline automation lanes, D31 clips, Master row, and Minimap for Arranger.

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};
use purloom_ui_core::{radius, type_scale, CanvasViewport, Elevation, InputState, TextAlign, PPQ};
use purloom_widgets::{
    db_to_fader_norm, draw_clip, draw_horizontal_slider, draw_icon, ClipContent, ClipSpec, Icon,
    PaintCtx, WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ArrangerRowLayout, ID_ARM_BASE, ID_AUTO_BASE, ID_CLIP_BASE, ID_GAIN_BASE,
    ID_MUTE_BASE, ID_SOLO_BASE, TRACK_HEADER_W,
};
use crate::snapshot::{ClipKindVm, StudioViewModel, TrackKindVm, TrackVm};

pub(crate) fn paint_rows_and_clips(
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::PushClip(layout.body_rect));

    let bar = vm.bar_ticks();
    let start_bar = (layout.viewport.origin_tick / bar).floor() as i32;
    for b in start_bar..(start_bar + vm.visible_bars as i32 + 2) {
        let bx = layout.viewport.tick_to_x(f64::from(b) * bar);
        if bx < layout.timeline_rect.x || bx > layout.timeline_rect.right() {
            continue;
        }
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, layout.timeline_rect.y),
            to: Point::new(bx, layout.timeline_rect.bottom()),
            width: 1.0,
            color: if b % 4 == 0 {
                pal.line
            } else {
                pal.line.with_alpha(0.45)
            },
        });
    }

    for row in &layout.rows {
        let Some(tr) = vm.tracks.iter().find(|t| t.id == row.track_id) else {
            continue;
        };
        let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
        if row.is_auto_lane {
            paint_auto_lane(ctx, row, tr, tcol, &layout.viewport);
            continue;
        }
        let selected = vm.selected_track_id == tr.id;
        let hdr_fill = if tr.kind == TrackKindVm::Group {
            pal.sheet_2
        } else if selected {
            pal.select.with_alpha(0.10)
        } else {
            pal.sheet
        };
        ctx.cmds.push(Command::Rect {
            rect: row.header,
            radius: 0.0,
            color: hdr_fill,
        });
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(row.header.x, row.header.y, 3.0, row.header.height),
            radius: 0.0,
            color: tcol,
        });

        if tr.kind == TrackKindVm::Group {
            if let Some(fr) = row.fold_btn {
                draw_icon(
                    if tr.folded {
                        Icon::Expand
                    } else {
                        Icon::Collapse
                    },
                    fr.inflate(-2.0),
                    pal.sub,
                    ctx.cmds,
                );
            }
            ctx.text.draw_label(
                &tr.name,
                &type_scale::LABEL_12,
                Rect::new(row.header.x + 24.0, row.header.y, 78.0, row.header.height),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            let cnt = format!("{} 轨", tr.child_count);
            ctx.text.draw_label(
                &cnt,
                &type_scale::CAPTION_10,
                Rect::new(row.header.x + 88.0, row.header.y, 38.0, row.header.height),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            if let Some(mr) = row.mute_btn {
                paint_msr_letter_btn(
                    ctx,
                    mr,
                    "M",
                    tr.mute,
                    pal.ink,
                    pal.raised,
                    input.hovered() == Some(ID_MUTE_BASE.child(tr.id)),
                    input.is_pressed(ID_MUTE_BASE.child(tr.id)),
                );
            }
            if let Some(sr) = row.solo_btn {
                paint_msr_letter_btn(
                    ctx,
                    sr,
                    "S",
                    tr.solo,
                    pal.playhead,
                    pal.on_primary,
                    input.hovered() == Some(ID_SOLO_BASE.child(tr.id)),
                    input.is_pressed(ID_SOLO_BASE.child(tr.id)),
                );
            }
            ctx.cmds.push(Command::Rect {
                rect: row.lane,
                radius: 0.0,
                color: tcol.with_alpha(0.06),
            });
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(
                    row.lane.x + 2.0,
                    row.lane.center().y - 3.0,
                    row.lane.width - 4.0,
                    6.0,
                ),
                radius: 2.0,
                color: tcol.with_alpha(0.24),
            });
        } else {
            let ic = if tr.kind == TrackKindVm::Midi {
                Icon::TrackMidi
            } else {
                Icon::TrackAudio
            };
            draw_icon(
                ic,
                Rect::new(row.header.x + 12.0, row.header.y + 8.0, 12.0, 12.0),
                pal.muted,
                ctx.cmds,
            );
            let name_right = row
                .auto_btn
                .or(row.mute_btn)
                .map_or(row.header.right() - 8.0, |b| b.x - 4.0);
            ctx.text.draw_label(
                &tr.name,
                &type_scale::LABEL_12,
                Rect::new(
                    row.header.x + 28.0,
                    row.header.y + 4.0,
                    (name_right - (row.header.x + 28.0)).max(16.0),
                    20.0,
                ),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            if let Some(ar) = row.auto_btn {
                let wid = ID_AUTO_BASE.child(tr.id);
                let hov = input.hovered() == Some(wid);
                let prs = input.is_pressed(wid);
                let (bg, bd, fg) = if tr.auto_open {
                    (pal.raised, pal.line_strong, pal.ink)
                } else if hov || prs {
                    (pal.sheet_3, pal.line_strong, pal.sub)
                } else {
                    (pal.sheet_2, pal.line, pal.muted)
                };
                Elevation::E1Raised.emit(ar, ar.height * 0.5, bg, pal, ctx.cmds);
                ctx.cmds.push(Command::Outline {
                    rect: ar,
                    radius: ar.height * 0.5,
                    width: 1.0,
                    color: bd,
                });
                draw_icon(Icon::Automation, ar.inflate(-3.0), fg, ctx.cmds);
            }
            if let Some(mr) = row.mute_btn {
                paint_msr_letter_btn(
                    ctx,
                    mr,
                    "M",
                    tr.mute,
                    pal.ink,
                    pal.raised,
                    input.hovered() == Some(ID_MUTE_BASE.child(tr.id)),
                    input.is_pressed(ID_MUTE_BASE.child(tr.id)),
                );
            }
            if let Some(sr) = row.solo_btn {
                paint_msr_letter_btn(
                    ctx,
                    sr,
                    "S",
                    tr.solo,
                    pal.playhead,
                    pal.on_primary,
                    input.hovered() == Some(ID_SOLO_BASE.child(tr.id)),
                    input.is_pressed(ID_SOLO_BASE.child(tr.id)),
                );
            }
            if let Some(arm_r) = row.arm_btn {
                let wid = ID_ARM_BASE.child(tr.id);
                let hov = input.hovered() == Some(wid);
                let prs = input.is_pressed(wid);
                let bg = if tr.arm {
                    pal.record.with_alpha(0.22)
                } else if hov || prs {
                    pal.sheet_3
                } else {
                    pal.sheet_2
                };
                Elevation::E1Raised.emit(arm_r, radius::CHIP, bg, pal, ctx.cmds);
                ctx.cmds.push(Command::Outline {
                    rect: arm_r,
                    radius: radius::CHIP,
                    width: 1.0,
                    color: if tr.arm { pal.record } else { pal.line },
                });
                ctx.cmds.push(Command::Circle {
                    center: arm_r.center(),
                    radius: 2.8,
                    color: if tr.arm {
                        pal.record
                    } else {
                        pal.record.with_alpha(0.65)
                    },
                });
            }
            if let Some(sr) = row.gain_slider {
                let _ = draw_horizontal_slider(
                    ctx,
                    sr,
                    db_to_fader_norm(tr.gain_db),
                    tcol,
                    WidgetState::from_input(ID_GAIN_BASE.child(tr.id), input),
                );
                let db_txt = format!("{:.1}", tr.gain_db);
                ctx.text.draw_label(
                    &db_txt,
                    &type_scale::MONO_10_5,
                    Rect::new(sr.right() + 4.0, sr.y - 1.0, 36.0, 16.0),
                    TextAlign::End,
                    pal.muted,
                    ctx.cmds,
                );
            }
            if selected {
                ctx.cmds.push(Command::Rect {
                    rect: row.lane,
                    radius: 0.0,
                    color: pal.select.with_alpha(0.04),
                });
            }
        }
        ctx.cmds.push(Command::Line {
            from: Point::new(row.header.x, row.header.bottom() - 0.5),
            to: Point::new(row.lane.right(), row.lane.bottom() - 0.5),
            width: 1.0,
            color: pal.line,
        });
    }

    ctx.cmds.push(Command::Line {
        from: Point::new(layout.timeline_rect.x, layout.ruler_rect.y),
        to: Point::new(layout.timeline_rect.x, layout.master_rect.bottom()),
        width: 1.0,
        color: pal.line,
    });

    ctx.cmds.push(Command::PushClip(layout.timeline_rect));
    for &(clip_id, cr) in &layout.clip_rects {
        if let Some(clip) = vm.clips.iter().find(|c| c.id == clip_id) {
            let content = match clip.kind {
                ClipKindVm::Audio => ClipContent::AudioWaveform(&clip.peaks),
                ClipKindVm::Midi => ClipContent::MidiNotes(&clip.mini_notes),
            };
            let mut spec = ClipSpec::new(&clip.title, clip.color(ctx.theme), content);
            spec.selected = vm.selected_clip_id == clip.id;
            spec.muted = clip.muted
                || vm
                    .tracks
                    .iter()
                    .find(|t| t.id == clip.track_id)
                    .is_some_and(|t| t.mute);
            spec.hovered = input.hovered() == Some(ID_CLIP_BASE.child(clip.id));
            draw_clip(ctx, cr, &spec);
        }
    }
    ctx.cmds.push(Command::PopClip);
    ctx.cmds.push(Command::PopClip);
}

fn paint_auto_lane(
    ctx: &mut PaintCtx<'_>,
    row: &ArrangerRowLayout,
    tr: &TrackVm,
    tcol: Color,
    vp: &CanvasViewport,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::Rect {
        rect: row.header,
        radius: 0.0,
        color: pal.sheet_2,
    });
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(row.header.x, row.header.y, 3.0, row.header.height),
        radius: 0.0,
        color: tcol.with_alpha(0.6),
    });
    draw_icon(
        Icon::ChevronUp,
        Rect::new(row.header.x + 12.0, row.header.y + 11.0, 10.0, 10.0),
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &tr.auto_label,
        &type_scale::LABEL_12,
        Rect::new(row.header.x + 26.0, row.header.y + 8.0, 96.0, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &tr.auto_readout,
        &type_scale::MONO_10_5,
        Rect::new(row.header.right() - 62.0, row.header.y + 8.0, 54.0, 16.0),
        TextAlign::End,
        tcol,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &tr.auto_source,
        &type_scale::CAPTION_10,
        Rect::new(row.header.x + 26.0, row.header.y + 28.0, 140.0, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    ctx.cmds.push(Command::Rect {
        rect: row.lane,
        radius: 0.0,
        color: tcol.with_alpha(0.05),
    });
    if tr.auto_points.len() >= 2 {
        let mut stroke_p = PathData::new();
        let mut fill_p = PathData::new();
        let pad = 8.0;
        let usable = (row.lane.height - pad * 2.0).max(4.0);
        let mut pts = Vec::with_capacity(tr.auto_points.len());
        for (i, ap) in tr.auto_points.iter().enumerate() {
            let pt = Point::new(
                vp.tick_to_x(ap.tick),
                row.lane.bottom() - pad - ap.value.clamp(0.0, 1.0) * usable,
            );
            pts.push(pt);
            if i == 0 {
                stroke_p.move_to(pt);
                fill_p.move_to(Point::new(pt.x, row.lane.bottom()));
                fill_p.line_to(pt);
            } else {
                stroke_p.line_to(pt);
                fill_p.line_to(pt);
            }
        }
        if let Some(last) = pts.last() {
            fill_p.line_to(Point::new(last.x, row.lane.bottom()));
            fill_p.close();
        }
        ctx.cmds.push(Command::Path {
            path: Arc::new(fill_p),
            fill: Some(tcol.with_alpha(0.11)),
            stroke: None,
        });
        let mut st = StrokeStyle::new(1.5, tcol);
        st.cap = LineCapStyle::Round;
        st.join = LineJoinStyle::Round;
        ctx.cmds.push(Command::Path {
            path: Arc::new(stroke_p),
            fill: None,
            stroke: Some(st),
        });
        for pt in pts {
            ctx.cmds.push(Command::Circle {
                center: pt,
                radius: 3.0,
                color: pal.raised,
            });
            ctx.cmds.push(Command::Arc {
                center: pt,
                radius: 3.0,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: 1.5,
                color: tcol,
            });
        }
    }
    ctx.cmds.push(Command::Line {
        from: Point::new(row.header.x, row.header.bottom() - 0.5),
        to: Point::new(row.lane.right(), row.lane.bottom() - 0.5),
        width: 1.0,
        color: pal.line,
    });
}

pub(crate) fn paint_master_and_minimap(
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
) {
    let pal = ctx.palette;
    let mr = layout.master_rect;
    ctx.cmds.push(Command::Rect {
        rect: mr,
        radius: 0.0,
        color: pal.sheet_2,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(mr.x, mr.y + 0.5),
        to: Point::new(mr.right(), mr.y + 0.5),
        width: 1.0,
        color: pal.line_strong,
    });
    let master_tr = vm.tracks.iter().find(|t| t.kind == TrackKindVm::Master);
    let master_name = master_tr.map_or("Master", |t| t.name.as_str());
    let master_route = master_tr.map_or("输出 1–2", |t| t.routing_label.as_str());
    let master_gain = format!("{:.1}", master_tr.map_or(0.0, |t| t.gain_db));
    ctx.text.draw_label(
        master_name,
        &type_scale::LABEL_12,
        Rect::new(mr.x + 12.0, mr.y, 52.0, mr.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        master_route,
        &type_scale::CAPTION_10,
        Rect::new(mr.x + 62.0, mr.y, 56.0, mr.height),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &master_gain,
        &type_scale::MONO_10_5,
        Rect::new(mr.x + TRACK_HEADER_W - 44.0, mr.y, 34.0, mr.height),
        TextAlign::End,
        pal.sub,
        ctx.cmds,
    );

    let wave_r = Rect::new(
        mr.x + TRACK_HEADER_W + 4.0,
        mr.y + 5.0,
        (mr.width - TRACK_HEADER_W - 8.0).max(4.0),
        mr.height - 10.0,
    );
    if !vm.master_peaks.is_empty() {
        purloom_widgets::draw_waveform_columns(
            wave_r,
            &vm.master_peaks,
            pal.ink.with_alpha(0.76),
            ctx.cmds,
        );
    } else {
        let lvl = master_tr
            .map_or(0.0, |t| (t.meter_l.max(t.meter_r)).clamp(0.0, 1.0));
        if lvl > 0.01 {
            ctx.cmds.push(Command::RoundedRect {
                rect: Rect::new(wave_r.x, wave_r.center().y - 3.0, wave_r.width * lvl, 6.0),
                radii: [3.0; 4],
                fill: pal.ink.with_alpha(0.55),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
        }
    }

    let mm = layout.minimap_rect;
    ctx.cmds.push(Command::Rect {
        rect: mm,
        radius: 0.0,
        color: pal.sheet,
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(mm.x, mm.y + 0.5),
        to: Point::new(mm.right(), mm.y + 0.5),
        width: 1.0,
        color: pal.line,
    });
    let bar = vm.bar_ticks();
    let max_clip_end = vm
        .clips
        .iter()
        .map(|c| c.start_tick + c.length_ticks)
        .fold(0.0_f64, f64::max);
    let total_ticks = max_clip_end
        .max(f64::from(vm.visible_bars.max(8)) * bar)
        .max(vm.loop_end_tick)
        .max(bar);
    let total_bars = (total_ticks / bar).ceil().max(1.0) as u32;
    let total_secs = (total_ticks / PPQ) * (60.0 / vm.bpm.max(20.0));
    let mins = (total_secs / 60.0).floor() as u32;
    let rem_secs = total_secs - f64::from(mins) * 60.0;
    let mm_summary = format!("{total_bars} 小节 · {mins:02}:{rem_secs:06.3}");
    ctx.text.draw_label(
        &mm_summary,
        &type_scale::MONO_10_5,
        Rect::new(mm.x + 12.0, mm.y, 160.0, mm.height),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    let map_r = Rect::new(
        mm.x + TRACK_HEADER_W + 6.0,
        mm.y + 4.0,
        (mm.width - TRACK_HEADER_W - 12.0).max(20.0),
        mm.height - 8.0,
    );
    ctx.cmds.push(Command::RoundedRect {
        rect: map_r,
        radii: [3.0; 4],
        fill: pal.well,
        border_width: 1.0,
        border_color: pal.line,
    });
    let vp_x0 = map_r.x + (layout.viewport.origin_tick / total_ticks) as f32 * map_r.width;
    let vp_w = ((f64::from(vm.visible_bars) * bar) / total_ticks) as f32 * map_r.width;
    let vp_box = Rect::new(
        vp_x0.clamp(map_r.x, map_r.right() - 12.0),
        map_r.y,
        vp_w.min(map_r.right() - vp_x0).max(12.0),
        map_r.height,
    );
    let non_master: Vec<&TrackVm> = vm
        .tracks
        .iter()
        .filter(|t| !matches!(t.kind, TrackKindVm::Return | TrackKindVm::Master | TrackKindVm::Group))
        .take(6)
        .collect();
    for (idx, tr) in non_master.iter().enumerate() {
        let ly = map_r.y + 2.5 + idx as f32 * 2.5;
        let col = tr.hue.color(ctx.theme).with_alpha(0.7);
        for clip in vm.clips.iter().filter(|c| c.track_id == tr.id) {
            let cx0 = map_r.x + ((clip.start_tick / total_ticks) as f32 * map_r.width).clamp(0.0, map_r.width);
            let cx1 = map_r.x
                + (((clip.start_tick + clip.length_ticks) / total_ticks) as f32 * map_r.width)
                    .clamp(0.0, map_r.width);
            if cx1 > cx0 {
                ctx.cmds.push(Command::Line {
                    from: Point::new(cx0, ly),
                    to: Point::new(cx1.max(cx0 + 2.0), ly),
                    width: 1.5,
                    color: col,
                });
            }
        }
    }
    ctx.cmds.push(Command::Outline {
        rect: vp_box,
        radius: 2.0,
        width: 1.25,
        color: pal.ink.with_alpha(0.65),
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_msr_letter_btn(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    letter: &str,
    active: bool,
    active_bg: Color,
    active_fg: Color,
    hovered: bool,
    pressed: bool,
) {
    let pal = ctx.palette;
    let (bg, bd, fg) = if active {
        (active_bg, active_bg, active_fg)
    } else if hovered || pressed {
        (pal.sheet_3, pal.line_strong, pal.ink)
    } else {
        (pal.sheet_2, pal.line, pal.muted)
    };
    Elevation::E1Raised.emit(rect, radius::CHIP, bg, pal, ctx.cmds);
    ctx.cmds.push(Command::Outline {
        rect,
        radius: radius::CHIP,
        width: 1.0,
        color: bd,
    });
    ctx.text.draw_label(
        letter,
        &type_scale::CAPTION_10,
        rect,
        TextAlign::Center,
        fg,
        ctx.cmds,
    );
}
