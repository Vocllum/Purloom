//! Track rows, inline automation lanes, D31 clips, Master row, and Minimap for Arranger.

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};
use purloom_ui_core::{type_scale, CanvasViewport, InputState, TextAlign, PPQ};
use purloom_widgets::{
    db_to_fader_norm, draw_clip, draw_horizontal_slider, draw_icon, draw_track_msr, ClipContent,
    ClipSpec, Icon, MsrSlot, PaintCtx, TrackMsrState, WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ArrangerRowLayout, ID_ARM_BASE, ID_AUTO_BASE, ID_CLIP_BASE, ID_GAIN_BASE,
    ID_MUTE_BASE, ID_SOLO_BASE, TRACK_HEADER_W,
};
use crate::snapshot::{synth_waveform, ClipKindVm, StudioViewModel, TrackKindVm, TrackVm};

pub(crate) fn paint_rows_and_clips(
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::PushClip(layout.body_rect));

    let bar = PPQ * 4.0;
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
        let tcol = tr.hue.color(ctx.theme);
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
                Rect::new(row.header.x + 104.0, row.header.y, 38.0, row.header.height),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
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
            ctx.text.draw_label(
                &tr.name,
                &type_scale::LABEL_12,
                Rect::new(row.header.x + 28.0, row.header.y + 4.0, 84.0, 20.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            let msr_r = Rect::new(row.header.right() - 80.0, row.header.y + 7.0, 72.0, 15.0);
            let hovered = if input.hovered() == Some(ID_AUTO_BASE.child(tr.id)) {
                Some(MsrSlot::Auto)
            } else if input.hovered() == Some(ID_MUTE_BASE.child(tr.id)) {
                Some(MsrSlot::Mute)
            } else if input.hovered() == Some(ID_SOLO_BASE.child(tr.id)) {
                Some(MsrSlot::Solo)
            } else if input.hovered() == Some(ID_ARM_BASE.child(tr.id)) {
                Some(MsrSlot::Arm)
            } else {
                None
            };
            let _ = draw_track_msr(
                ctx,
                msr_r,
                TrackMsrState {
                    mute: tr.mute,
                    solo: tr.solo,
                    arm: tr.arm,
                    auto_open: Some(tr.auto_open),
                    hovered,
                    pressed: None,
                },
            );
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
    ctx.text.draw_label(
        "Master",
        &type_scale::LABEL_12,
        Rect::new(mr.x + 12.0, mr.y, 52.0, mr.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "输出 1–2",
        &type_scale::CAPTION_10,
        Rect::new(mr.x + 62.0, mr.y, 56.0, mr.height),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "0.0",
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
    let peaks = synth_waveform(999, 1024, 0.72);
    purloom_widgets::draw_waveform_columns(wave_r, &peaks, pal.ink.with_alpha(0.76), ctx.cmds);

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
    ctx.text.draw_label(
        "32 小节 · 01:04.000",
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
    let total_ticks = 32.0 * PPQ * 4.0;
    let vp_x0 = map_r.x + (layout.viewport.origin_tick / total_ticks) as f32 * map_r.width;
    let vp_w = ((f64::from(vm.visible_bars) * PPQ * 4.0) / total_ticks) as f32 * map_r.width;
    let vp_box = Rect::new(
        vp_x0,
        map_r.y,
        vp_w.min(map_r.right() - vp_x0).max(12.0),
        map_r.height,
    );
    for (idx, tr) in vm.tracks.iter().take(6).enumerate() {
        let ly = map_r.y + 2.5 + idx as f32 * 2.5;
        ctx.cmds.push(Command::Line {
            from: Point::new(map_r.x + map_r.width * 0.25, ly),
            to: Point::new(map_r.right() - 6.0, ly),
            width: 1.25,
            color: tr.hue.color(ctx.theme).with_alpha(0.7),
        });
    }
    ctx.cmds.push(Command::Outline {
        rect: vp_box,
        radius: 2.0,
        width: 1.25,
        color: pal.ink.with_alpha(0.65),
    });
}
