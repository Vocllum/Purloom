//! Track rows, inline automation lanes, D31 clips, Master row, and Minimap for Arranger.

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};
use purloom_ui_core::{radius, type_scale, CanvasViewport, Elevation, InputState, TextAlign, PPQ};
use purloom_widgets::{
    db_to_fader_norm, draw_clip, draw_icon, draw_well_crafted, ClipContent, ClipSpec, Icon,
    PaintCtx, WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ArrangerRowLayout, ID_ARM_BASE, ID_AUTO_BASE, ID_CLIP_BASE, ID_GAIN_BASE,
    ID_MUTE_BASE, ID_SOLO_BASE, TRACK_HEADER_W,
};
use crate::snapshot::{ClipKindVm, ClipVm, EditTool, StudioViewModel, TrackKindVm, TrackVm};

/// Interactive Smart Clip pointer zones on Arranger clips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SmartClipZone {
    TrimLeft,
    TrimRight,
    FadeIn,
    FadeOut,
    LoopBrace,
    Move,
    TimeSelect,
}

/// Computes `(title_rect, count_badge_rect)` for a Group track header so the right-aligned
/// track count badge sits cleanly before mute/solo controls and the track title stops at least
/// `6px` to the left of the badge.
pub(crate) fn group_header_label_rects(row: &ArrangerRowLayout, cnt_text_w: f32) -> (Rect, Rect) {
    let title_left = row
        .fold_btn
        .map_or(row.header.x + 12.0, |fr| fr.right() + 4.0);
    let controls_left = [row.auto_btn, row.mute_btn, row.solo_btn, row.arm_btn]
        .into_iter()
        .flatten()
        .map(|r| r.x)
        .min_by(|a, b| a.total_cmp(b))
        .unwrap_or(row.header.right() - 8.0);
    let badge_right = (controls_left - 6.0).max(title_left);
    let avail = (badge_right - title_left).max(0.0);
    let badge_w = cnt_text_w.ceil().max(18.0).min(avail);
    let badge_rect = Rect::new(
        badge_right - badge_w,
        row.header.y,
        badge_w,
        row.header.height,
    );
    let title_right = (badge_rect.x - 6.0).max(title_left);
    let title_rect = Rect::new(
        title_left,
        row.header.y,
        (title_right - title_left).max(0.0),
        row.header.height,
    );
    (title_rect, badge_rect)
}

/// Resolves which Smart Clip pointer zone a point `pos` hits inside `cr`.
pub(crate) fn hit_smart_clip_zone(
    cr: Rect,
    pos: Point,
    fade_in_px: f32,
    fade_out_px: f32,
) -> SmartClipZone {
    let header_h = if cr.height >= 34.0 {
        17.0
    } else {
        (cr.height * 0.42).clamp(11.0, 16.0)
    };
    let top_y = cr.y + header_h;
    let max_fade = cr.width * 0.45;
    let fi = fade_in_px.clamp(0.0, max_fade);
    let fo = fade_out_px.clamp(0.0, max_fade);

    let edge_w = if cr.width >= 24.0 {
        6.0
    } else {
        (cr.width * 0.22).clamp(2.0, 6.0)
    };
    if pos.x <= cr.x + edge_w {
        return SmartClipZone::TrimLeft;
    }
    if pos.x >= cr.right() - edge_w {
        return SmartClipZone::TrimRight;
    }

    if cr.width > 28.0 {
        let fi_c = Point::new(cr.x + fi.max(5.0), top_y + 4.0);
        if (pos.x - fi_c.x).hypot(pos.y - fi_c.y) <= 7.0
            || (fi < 6.0 && pos.x >= cr.x + edge_w && pos.x <= cr.x + 14.0 && pos.y <= top_y + 7.0)
        {
            return SmartClipZone::FadeIn;
        }
        let fo_c = Point::new(cr.right() - fo.max(5.0), top_y + 4.0);
        if (pos.x - fo_c.x).hypot(pos.y - fo_c.y) <= 7.0
            || (fo < 6.0
                && pos.x <= cr.right() - edge_w
                && pos.x >= cr.right() - 14.0
                && pos.y <= top_y + 7.0)
        {
            return SmartClipZone::FadeOut;
        }
    }

    if cr.width > 28.0 && cr.height >= 24.0 && pos.y <= cr.y + 5.0 {
        return SmartClipZone::LoopBrace;
    }

    if cr.height >= 28.0 && pos.y > cr.y + cr.height * 0.56 {
        SmartClipZone::TimeSelect
    } else {
        SmartClipZone::Move
    }
}

fn clip_loop_dividers_x(clip: &ClipVm, bar_ticks: f64, px_per_tick: f64) -> Vec<f32> {
    if !clip.loop_enabled || clip.loop_bars <= 0.0 || bar_ticks <= 0.0 || px_per_tick <= 0.0 {
        return Vec::new();
    }
    let loop_ticks = f64::from(clip.loop_bars) * bar_ticks;
    if loop_ticks <= 1.0 || clip.length_ticks <= loop_ticks + 1.0 {
        return Vec::new();
    }
    let count = ((clip.length_ticks / loop_ticks).floor() as usize).min(64);
    let mut out = Vec::with_capacity(count);
    for k in 1..=count {
        let t = k as f64 * loop_ticks;
        if t >= clip.length_ticks - 1.0 {
            break;
        }
        out.push((t * px_per_tick) as f32);
    }
    out
}

fn arranger_snap_ticks(vm: &StudioViewModel) -> f64 {
    let bar_beats = (vm.bar_ticks() / PPQ).max(1.0) as f32;
    let beats = crate::piano_roll::snap_label_to_beats(&vm.snap_label, bar_beats, 64.0);
    if beats > 0.0 {
        f64::from(beats) * PPQ
    } else {
        PPQ * 0.25
    }
}

pub(crate) fn paint_rows_and_clips(
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
    dark_scenic_timeline: bool,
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
        let grid_col = if dark_scenic_timeline {
            Color::rgb(0xCC, 0xF2, 0xF7).with_alpha(if b % 4 == 0 { 0.22 } else { 0.09 })
        } else if b % 4 == 0 {
            pal.line
        } else {
            pal.line.with_alpha(0.45)
        };
        ctx.cmds.push(Command::Line {
            from: Point::new(bx, layout.timeline_rect.y),
            to: Point::new(bx, layout.timeline_rect.bottom()),
            width: 1.0,
            color: grid_col,
        });
    }

    let body_vp = layout.body_rect;
    for row in &layout.rows {
        if row.header.bottom() <= body_vp.y || row.header.y >= body_vp.bottom() {
            continue;
        }
        let Some(tr) = vm.tracks.iter().find(|t| t.id == row.track_id) else {
            continue;
        };
        let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
        if row.is_auto_lane {
            paint_auto_lane(
                ctx,
                row,
                tr,
                tcol,
                &layout.viewport,
                body_vp,
                dark_scenic_timeline,
            );
            continue;
        }
        let selected = vm.selected_track_id == tr.id || vm.selected_track_ids.contains(&tr.id);
        let hdr_fill = if tr.kind == TrackKindVm::Group {
            pal.sheet_2
        } else if selected {
            pal.sheet
                .mix(pal.select, if ctx.is_dark() { 0.16 } else { 0.09 })
        } else {
            pal.sheet
        };
        ctx.cmds.push(Command::Rect {
            rect: row.header,
            radius: 0.0,
            color: hdr_fill,
        });
        let indent_x = if tr.parent_group.is_some() { 8.0 } else { 0.0 };
        if let Some(parent_id) = tr.parent_group {
            let pcol = vm
                .tracks
                .iter()
                .find(|g| g.id == parent_id)
                .map(|g| g.custom_color.unwrap_or_else(|| g.hue.color(ctx.theme)))
                .unwrap_or(pal.line_strong);
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(row.header.x + 3.0, row.header.y, 2.0, row.header.height),
                radius: 0.0,
                color: pcol.with_alpha(0.45),
            });
        }
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(
                row.header.x + indent_x + 4.0,
                row.header.y + 5.0,
                4.0,
                (row.header.height - 10.0).max(6.0),
            ),
            radius: 2.0,
            color: tcol,
        });
        if selected && tr.kind != TrackKindVm::Group {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(row.header.x, row.header.y, 2.0, row.header.height),
                radius: 0.0,
                color: pal.select,
            });
        }

        let mute_active_bg = Color::rgb(0xD8, 0x90, 0x20);
        let mute_active_fg = Color::rgb(0x14, 0x16, 0x1A);
        let solo_active_bg = pal.playhead;
        let solo_active_fg = pal.on_primary;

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
            let cnt = format!("{} 轨", tr.child_count);
            let (cnt_w, _) = ctx.text.measure(&cnt, &type_scale::CAPTION_10);
            let (title_rect, badge_rect) = group_header_label_rects(row, cnt_w);
            if title_rect.width >= 4.0
                && title_rect.y >= body_vp.y
                && title_rect.bottom() <= body_vp.bottom()
            {
                ctx.cmds.push(Command::PushClip(title_rect));
                ctx.text.draw_label(
                    &tr.name,
                    &type_scale::LABEL_13.with_weight(600),
                    title_rect,
                    TextAlign::Start,
                    pal.ink,
                    ctx.cmds,
                );
                ctx.cmds.push(Command::PopClip);
            }
            if badge_rect.width >= 4.0
                && badge_rect.y >= body_vp.y
                && badge_rect.bottom() <= body_vp.bottom()
            {
                ctx.text.draw_label(
                    &cnt,
                    &type_scale::CAPTION_10,
                    badge_rect,
                    TextAlign::End,
                    pal.muted,
                    ctx.cmds,
                );
            }
            if let Some(mr) = row
                .mute_btn
                .filter(|r| r.y >= body_vp.y && r.bottom() <= body_vp.bottom())
            {
                paint_msr_letter_btn(
                    ctx,
                    mr,
                    "M",
                    tr.mute,
                    mute_active_bg,
                    mute_active_fg,
                    input.hovered() == Some(ID_MUTE_BASE.child(tr.id)),
                    input.is_pressed(ID_MUTE_BASE.child(tr.id)),
                );
            }
            if let Some(sr) = row
                .solo_btn
                .filter(|r| r.y >= body_vp.y && r.bottom() <= body_vp.bottom())
            {
                paint_msr_letter_btn(
                    ctx,
                    sr,
                    "S",
                    tr.solo,
                    solo_active_bg,
                    solo_active_fg,
                    input.hovered() == Some(ID_SOLO_BASE.child(tr.id)),
                    input.is_pressed(ID_SOLO_BASE.child(tr.id)),
                );
            }
            if let Some(meter_r) = row.meter_rect {
                paint_track_header_meter(ctx, meter_r, tr);
            }
            let (group_wash, group_bar) = if dark_scenic_timeline {
                let lit = tcol.mix(Color::rgb(0xE8, 0xFA, 0xFC), 0.35);
                (lit.with_alpha(0.10), lit.with_alpha(0.36))
            } else {
                (tcol.with_alpha(0.06), tcol.with_alpha(0.24))
            };
            ctx.cmds.push(Command::Rect {
                rect: row.lane,
                radius: 0.0,
                color: group_wash,
            });
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(
                    row.lane.x + 2.0,
                    row.lane.center().y - 3.0,
                    row.lane.width - 4.0,
                    6.0,
                ),
                radius: 2.0,
                color: group_bar,
            });
        } else {
            let text_left = row.header.x + indent_x + 13.0;
            let top_right = row
                .gain_slider
                .map_or(row.header.right() - 18.0, |g| g.x - 6.0);
            let bot_right = row
                .auto_btn
                .or(row.mute_btn)
                .map_or(row.header.right() - 18.0, |b| b.x - 6.0);
            let name_rect = Rect::new(
                text_left,
                row.header.y + 6.0,
                (top_right - text_left).max(16.0),
                19.0,
            );
            if name_rect.y >= body_vp.y && name_rect.bottom() <= body_vp.bottom() {
                ctx.cmds.push(Command::PushClip(name_rect));
                ctx.text.draw_label(
                    &tr.name,
                    &type_scale::LABEL_13.with_weight(600),
                    name_rect,
                    TextAlign::Start,
                    pal.ink,
                    ctx.cmds,
                );
                ctx.cmds.push(Command::PopClip);
            }
            let sub_text = tr
                .inserts
                .first()
                .filter(|s| !s.trim().is_empty())
                .map(String::as_str)
                .unwrap_or_else(|| {
                    if !tr.input_label.trim().is_empty() {
                        tr.input_label.as_str()
                    } else {
                        tr.kind.badge_label()
                    }
                });
            let sub_rect = Rect::new(
                text_left,
                row.header.y + 29.0,
                (bot_right - text_left).max(16.0),
                17.0,
            );
            if sub_rect.y >= body_vp.y && sub_rect.bottom() <= body_vp.bottom() {
                ctx.cmds.push(Command::PushClip(sub_rect));
                ctx.text.draw_label(
                    sub_text,
                    &type_scale::SMALL_10_5,
                    sub_rect,
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
                ctx.cmds.push(Command::PopClip);
            }
            if let Some(gr) = row.gain_slider {
                let g_state = WidgetState::from_input(ID_GAIN_BASE.child(tr.id), input);
                if g_state.hovered || g_state.pressed {
                    ctx.cmds.push(Command::RoundedRect {
                        rect: gr,
                        radii: [radius::CHIP; 4],
                        fill: pal.sheet_2.with_alpha(0.75),
                        border_width: 0.75,
                        border_color: if g_state.pressed {
                            pal.select
                        } else {
                            pal.line
                        },
                    });
                }
                let track_bar_y = gr.bottom() - 2.5;
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(gr.x + 4.0, track_bar_y, (gr.width - 6.0).max(0.0), 1.5),
                    radius: 0.75,
                    color: pal.line.with_alpha(0.45),
                });
                let norm = db_to_fader_norm(tr.gain_db);
                let fill_w = ((gr.width - 6.0) * norm).clamp(0.0, (gr.width - 6.0).max(0.0));
                if fill_w > 1.0 {
                    ctx.cmds.push(Command::Rect {
                        rect: Rect::new(gr.x + 4.0, track_bar_y, fill_w, 1.5),
                        radius: 0.75,
                        color: tcol.with_alpha(0.82),
                    });
                }
                if gr.y >= body_vp.y && gr.bottom() <= body_vp.bottom() {
                    let db_txt = if tr.gain_db <= -59.5 {
                        "-∞ dB".to_owned()
                    } else {
                        format!("{:.1} dB", tr.gain_db)
                    };
                    ctx.text.draw_label(
                        &db_txt,
                        &type_scale::MONO_10_5.with_size(10.0),
                        Rect::new(gr.x + 2.0, gr.y, (gr.width - 4.0).max(0.0), gr.height - 3.0),
                        TextAlign::End,
                        if g_state.hovered || g_state.pressed {
                            pal.ink
                        } else {
                            pal.sub
                        },
                        ctx.cmds,
                    );
                }
            }
            if let Some(ar) = row.auto_btn {
                let wid = ID_AUTO_BASE.child(tr.id);
                let hov = input.hovered() == Some(wid);
                let prs = input.is_pressed(wid);
                let (bg, bd, fg) = if tr.auto_open {
                    (pal.select, pal.select, pal.on_primary)
                } else if hov || prs {
                    (pal.raised, pal.line_strong, pal.ink)
                } else {
                    (
                        pal.sheet_2.with_alpha(0.55),
                        pal.line.with_alpha(0.28),
                        pal.muted,
                    )
                };
                if tr.auto_open || hov {
                    Elevation::E1Raised.emit(ar, radius::CONTROL, bg, pal, ctx.cmds);
                } else {
                    ctx.cmds.push(Command::RoundedRect {
                        rect: ar,
                        radii: [radius::CONTROL; 4],
                        fill: bg,
                        border_width: 0.0,
                        border_color: Color::TRANSPARENT,
                    });
                }
                ctx.cmds.push(Command::Outline {
                    rect: ar,
                    radius: radius::CONTROL,
                    width: 0.65,
                    color: bd,
                });
                draw_icon(Icon::Automation, ar.inflate(-3.5), fg, ctx.cmds);
            }
            if let Some(mr) = row
                .mute_btn
                .filter(|r| r.y >= body_vp.y && r.bottom() <= body_vp.bottom())
            {
                paint_msr_letter_btn(
                    ctx,
                    mr,
                    "M",
                    tr.mute,
                    mute_active_bg,
                    mute_active_fg,
                    input.hovered() == Some(ID_MUTE_BASE.child(tr.id)),
                    input.is_pressed(ID_MUTE_BASE.child(tr.id)),
                );
            }
            if let Some(sr) = row
                .solo_btn
                .filter(|r| r.y >= body_vp.y && r.bottom() <= body_vp.bottom())
            {
                paint_msr_letter_btn(
                    ctx,
                    sr,
                    "S",
                    tr.solo,
                    solo_active_bg,
                    solo_active_fg,
                    input.hovered() == Some(ID_SOLO_BASE.child(tr.id)),
                    input.is_pressed(ID_SOLO_BASE.child(tr.id)),
                );
            }
            if let Some(arm_r) = row.arm_btn {
                let wid = ID_ARM_BASE.child(tr.id);
                let hov = input.hovered() == Some(wid);
                let prs = input.is_pressed(wid);
                let bg = if tr.arm {
                    pal.record
                } else if hov || prs {
                    pal.raised
                } else {
                    pal.sheet_2.with_alpha(0.55)
                };
                if tr.arm || hov {
                    Elevation::E1Raised.emit(arm_r, radius::CONTROL, bg, pal, ctx.cmds);
                } else {
                    ctx.cmds.push(Command::RoundedRect {
                        rect: arm_r,
                        radii: [radius::CONTROL; 4],
                        fill: bg,
                        border_width: 0.0,
                        border_color: Color::TRANSPARENT,
                    });
                }
                ctx.cmds.push(Command::Outline {
                    rect: arm_r,
                    radius: radius::CONTROL,
                    width: 0.65,
                    color: if tr.arm {
                        pal.record
                    } else if hov || prs {
                        pal.line_strong
                    } else {
                        pal.line.with_alpha(0.28)
                    },
                });
                ctx.cmds.push(Command::Circle {
                    center: arm_r.center(),
                    radius: 3.0,
                    color: if tr.arm {
                        Color::rgb(0xFF, 0xFA, 0xFA)
                    } else {
                        pal.record.with_alpha(0.72)
                    },
                });
            }
            if let Some(meter_r) = row.meter_rect {
                paint_track_header_meter(ctx, meter_r, tr);
            }
            if selected {
                ctx.cmds.push(Command::Rect {
                    rect: row.lane,
                    radius: 0.0,
                    color: if dark_scenic_timeline {
                        Color::rgb(0x88, 0xE6, 0xF5).with_alpha(0.07)
                    } else {
                        pal.select.with_alpha(0.04)
                    },
                });
            }
        }
        if dark_scenic_timeline {
            ctx.cmds.push(Command::Line {
                from: Point::new(row.header.x, row.header.bottom() - 0.5),
                to: Point::new(row.header.right(), row.header.bottom() - 0.5),
                width: 1.0,
                color: pal.line,
            });
            ctx.cmds.push(Command::Line {
                from: Point::new(row.lane.x, row.lane.bottom() - 0.5),
                to: Point::new(row.lane.right(), row.lane.bottom() - 0.5),
                width: 1.0,
                color: Color::rgb(0xCC, 0xF2, 0xF7).with_alpha(0.14),
            });
        } else {
            ctx.cmds.push(Command::Line {
                from: Point::new(row.header.x, row.header.bottom() - 0.5),
                to: Point::new(row.lane.right(), row.lane.bottom() - 0.5),
                width: 1.0,
                color: pal.line,
            });
        }
    }

    ctx.cmds.push(Command::Line {
        from: Point::new(layout.timeline_rect.x, layout.ruler_rect.y),
        to: Point::new(layout.timeline_rect.x, layout.master_rect.bottom()),
        width: 1.0,
        color: pal.line,
    });

    ctx.cmds.push(Command::PushClip(layout.timeline_rect));
    let bar_ticks = vm.bar_ticks();
    let px_per_tick = layout.viewport.px_per_tick;
    let snap_grid = arranger_snap_ticks(vm);
    let tl_vp = layout.timeline_rect;
    for &(clip_id, cr) in &layout.clip_rects {
        if cr.bottom() <= tl_vp.y
            || cr.y >= tl_vp.bottom()
            || cr.right() <= tl_vp.x
            || cr.x >= tl_vp.right()
        {
            continue;
        }
        if let Some(clip) = vm.clips.iter().find(|c| c.id == clip_id) {
            let content = match clip.kind {
                ClipKindVm::Audio => ClipContent::AudioWaveform(&clip.peaks),
                ClipKindVm::Midi => ClipContent::MidiNotes(&clip.mini_notes),
            };
            let clip_col = clip.color(ctx.theme);
            let title_visible = cr.y >= tl_vp.y && cr.y + 18.0 <= tl_vp.bottom();
            let title_str = if title_visible {
                clip.title.as_str()
            } else {
                ""
            };
            let mut spec = ClipSpec::new(title_str, clip_col, content);
            spec.selected = vm.selected_clip_id == clip.id;
            spec.muted = clip.muted
                || vm
                    .tracks
                    .iter()
                    .find(|t| t.id == clip.track_id)
                    .is_some_and(|t| t.mute);
            let wid = ID_CLIP_BASE.child(clip.id);
            spec.hovered = input.hovered() == Some(wid);
            spec.fade_in_px = (clip.fade_in_ticks * px_per_tick) as f32;
            spec.fade_out_px = (clip.fade_out_ticks * px_per_tick) as f32;
            let loop_divs = clip_loop_dividers_x(clip, bar_ticks, px_per_tick);
            spec.loop_dividers_x = &loop_divs;
            draw_clip(ctx, cr, &spec);

            if clip.loop_enabled && cr.width > 20.0 {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(cr.x + 4.0, cr.y + 1.0, (cr.width - 8.0).max(0.0), 2.0),
                    radius: 1.0,
                    color: clip_col.with_alpha(0.55),
                });
            }

            let is_dragging = input.is_dragging(wid);
            if (spec.hovered || is_dragging) && cr.width > 16.0 {
                if let Some(pos) = input.pointer {
                    if vm.edit_tool == EditTool::Slice && cr.contains(pos) {
                        let raw_t = layout.viewport.x_to_tick(pos.x).max(0.0);
                        let cut_t = if vm.arr_snap_enabled && !input.mods.shift {
                            layout.viewport.snap_tick(raw_t, snap_grid, None)
                        } else {
                            raw_t
                        }
                        .clamp(clip.start_tick, clip.start_tick + clip.length_ticks);
                        let sx = layout.viewport.tick_to_x(cut_t);
                        if is_dragging {
                            ctx.cmds.push(Command::Line {
                                from: Point::new(sx, layout.timeline_rect.y),
                                to: Point::new(sx, layout.timeline_rect.bottom()),
                                width: 1.0,
                                color: pal.record.with_alpha(0.32),
                            });
                        }
                        ctx.cmds.push(Command::Line {
                            from: Point::new(sx, cr.y),
                            to: Point::new(sx, cr.bottom()),
                            width: 1.5,
                            color: pal.record.with_alpha(0.88),
                        });
                    } else if cr.contains(pos) || is_dragging {
                        let zone = hit_smart_clip_zone(cr, pos, spec.fade_in_px, spec.fade_out_px);
                        paint_smart_clip_zone_affordance(
                            ctx,
                            cr,
                            zone,
                            pos,
                            spec.fade_in_px,
                            spec.fade_out_px,
                        );
                    }
                }
            }
        }
    }

    if vm.edit_tool != EditTool::Slice {
        if let Some(drag_clip) = vm
            .clips
            .iter()
            .find(|c| input.is_dragging(ID_CLIP_BASE.child(c.id)))
        {
            paint_snap_alignment_guides(ctx, layout, vm, drag_clip, snap_grid, input.mods.shift);
        }
    }
    ctx.cmds.push(Command::PopClip);
    ctx.cmds.push(Command::PopClip);
}

fn paint_smart_clip_zone_affordance(
    ctx: &mut PaintCtx<'_>,
    cr: Rect,
    zone: SmartClipZone,
    pos: Point,
    fade_in_px: f32,
    fade_out_px: f32,
) {
    let pal = ctx.palette;
    let header_h = if cr.height >= 34.0 {
        17.0
    } else {
        (cr.height * 0.42).clamp(11.0, 16.0)
    };
    let top_y = cr.y + header_h;
    let max_fade = cr.width * 0.45;
    let fi = fade_in_px.clamp(0.0, max_fade);
    let fo = fade_out_px.clamp(0.0, max_fade);

    match zone {
        SmartClipZone::TrimLeft => {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(cr.x + 1.0, cr.y + 3.0, 3.0, (cr.height - 6.0).max(2.0)),
                radius: 1.5,
                color: pal.select,
            });
        }
        SmartClipZone::TrimRight => {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(
                    cr.right() - 4.0,
                    cr.y + 3.0,
                    3.0,
                    (cr.height - 6.0).max(2.0),
                ),
                radius: 1.5,
                color: pal.select,
            });
        }
        SmartClipZone::FadeIn => {
            let c = Point::new(cr.x + fi.max(5.0), top_y + 4.0);
            ctx.cmds.push(Command::Arc {
                center: c,
                radius: 4.5,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: 1.5,
                color: pal.select,
            });
        }
        SmartClipZone::FadeOut => {
            let c = Point::new(cr.right() - fo.max(5.0), top_y + 4.0);
            ctx.cmds.push(Command::Arc {
                center: c,
                radius: 4.5,
                start: 0.0,
                sweep: std::f32::consts::TAU,
                width: 1.5,
                color: pal.select,
            });
        }
        SmartClipZone::LoopBrace => {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(cr.x + 3.0, cr.y + 1.0, (cr.width - 6.0).max(0.0), 3.0),
                radius: 1.5,
                color: pal.select,
            });
        }
        SmartClipZone::TimeSelect => {
            let split_y = cr.y + cr.height * 0.56;
            let sel_r = Rect::new(
                cr.x + 1.0,
                split_y,
                (cr.width - 2.0).max(0.0),
                (cr.bottom() - split_y - 1.0).max(0.0),
            );
            ctx.cmds.push(Command::Rect {
                rect: sel_r,
                radius: 1.5,
                color: pal.select.with_alpha(0.14),
            });
            let ix = pos.x.clamp(cr.x + 1.0, cr.right() - 1.0);
            ctx.cmds.push(Command::Line {
                from: Point::new(ix, split_y + 1.0),
                to: Point::new(ix, cr.bottom() - 2.0),
                width: 1.0,
                color: pal.select.with_alpha(0.75),
            });
        }
        SmartClipZone::Move => {}
    }
}

fn paint_snap_alignment_guides(
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    drag_clip: &ClipVm,
    snap_grid: f64,
    fine_shift: bool,
) {
    let pal = ctx.palette;
    let start_t = drag_clip.start_tick;
    let end_t = drag_clip.start_tick + drag_clip.length_ticks;
    for edge_t in [start_t, end_t] {
        let mut aligned_peer = false;
        for other in &vm.clips {
            if other.id == drag_clip.id {
                continue;
            }
            if (other.start_tick - edge_t).abs() < 1.0
                || ((other.start_tick + other.length_ticks) - edge_t).abs() < 1.0
            {
                aligned_peer = true;
                break;
            }
        }
        let aligned_playhead = (vm.playhead_tick - edge_t).abs() < 1.0;
        let aligned_grid = vm.arr_snap_enabled
            && !fine_shift
            && snap_grid > 0.0
            && (edge_t - (edge_t / snap_grid).round() * snap_grid).abs() < 1.0;
        if aligned_peer || aligned_playhead || aligned_grid {
            let x = layout.viewport.tick_to_x(edge_t);
            if x >= layout.timeline_rect.x && x <= layout.timeline_rect.right() {
                let color = if aligned_playhead {
                    pal.playhead.with_alpha(0.75)
                } else if aligned_peer {
                    pal.select.with_alpha(0.72)
                } else {
                    pal.select.with_alpha(0.32)
                };
                ctx.cmds.push(Command::Line {
                    from: Point::new(x, layout.timeline_rect.y),
                    to: Point::new(x, layout.timeline_rect.bottom()),
                    width: if aligned_peer || aligned_playhead {
                        1.25
                    } else {
                        1.0
                    },
                    color,
                });
            }
        }
    }
}

fn paint_auto_lane(
    ctx: &mut PaintCtx<'_>,
    row: &ArrangerRowLayout,
    tr: &TrackVm,
    tcol: Color,
    vp: &CanvasViewport,
    body_vp: Rect,
    dark_scenic_timeline: bool,
) {
    let pal = ctx.palette;
    let auto_col = if dark_scenic_timeline {
        tcol.mix(Color::rgb(0xEC, 0xFC, 0xFE), 0.38)
    } else {
        tcol
    };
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
    let label_rect = Rect::new(row.header.x + 26.0, row.header.y + 8.0, 96.0, 16.0);
    if label_rect.y >= body_vp.y && label_rect.bottom() <= body_vp.bottom() {
        ctx.text.draw_label(
            crate::snapshot::automation_label(&tr.auto_label),
            &type_scale::LABEL_12,
            label_rect,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }
    let readout_rect = Rect::new(row.header.right() - 62.0, row.header.y + 8.0, 54.0, 16.0);
    if readout_rect.y >= body_vp.y && readout_rect.bottom() <= body_vp.bottom() {
        ctx.text.draw_label(
            &tr.auto_readout,
            &type_scale::MONO_10_5,
            readout_rect,
            TextAlign::End,
            tcol,
            ctx.cmds,
        );
    }
    let source_rect = Rect::new(row.header.x + 26.0, row.header.y + 28.0, 140.0, 14.0);
    if source_rect.y >= body_vp.y && source_rect.bottom() <= body_vp.bottom() {
        ctx.text.draw_label(
            &tr.auto_source,
            &type_scale::CAPTION_10,
            source_rect,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::Rect {
        rect: row.lane,
        radius: 0.0,
        color: auto_col.with_alpha(if dark_scenic_timeline { 0.08 } else { 0.05 }),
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
            fill: Some(auto_col.with_alpha(if dark_scenic_timeline { 0.16 } else { 0.11 })),
            stroke: None,
        });
        let mut st = StrokeStyle::new(1.5, auto_col);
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
                color: auto_col,
            });
        }
    }
    if dark_scenic_timeline {
        ctx.cmds.push(Command::Line {
            from: Point::new(row.header.x, row.header.bottom() - 0.5),
            to: Point::new(row.header.right(), row.header.bottom() - 0.5),
            width: 1.0,
            color: pal.line,
        });
        ctx.cmds.push(Command::Line {
            from: Point::new(row.lane.x, row.lane.bottom() - 0.5),
            to: Point::new(row.lane.right(), row.lane.bottom() - 0.5),
            width: 1.0,
            color: Color::rgb(0xCC, 0xF2, 0xF7).with_alpha(0.14),
        });
    } else {
        ctx.cmds.push(Command::Line {
            from: Point::new(row.header.x, row.header.bottom() - 0.5),
            to: Point::new(row.lane.right(), row.lane.bottom() - 0.5),
            width: 1.0,
            color: pal.line,
        });
    }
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
            pal.sub.with_alpha(0.38),
            ctx.cmds,
        );
    } else {
        let lvl = master_tr.map_or(0.0, |t| (t.meter_l.max(t.meter_r)).clamp(0.0, 1.0));
        if lvl > 0.01 {
            ctx.cmds.push(Command::RoundedRect {
                rect: Rect::new(wave_r.x, wave_r.center().y - 3.0, wave_r.width * lvl, 6.0),
                radii: [3.0; 4],
                fill: pal.sub.with_alpha(0.32),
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
        .filter(|t| {
            !matches!(
                t.kind,
                TrackKindVm::Return | TrackKindVm::Master | TrackKindVm::Group
            )
        })
        .take(6)
        .collect();
    for (idx, tr) in non_master.iter().enumerate() {
        let ly = map_r.y + 2.5 + idx as f32 * 2.5;
        let col = tr.hue.color(ctx.theme).with_alpha(0.7);
        for clip in vm.clips.iter().filter(|c| c.track_id == tr.id) {
            let cx0 = map_r.x
                + ((clip.start_tick / total_ticks) as f32 * map_r.width).clamp(0.0, map_r.width);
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

fn paint_track_header_meter(ctx: &mut PaintCtx<'_>, rect: Rect, tr: &TrackVm) {
    let pal = ctx.palette;
    draw_well_crafted(rect, 2.0, Some(pal.well), pal, ctx.craft, ctx.cmds);
    let inner = rect.inflate(-1.0);
    if inner.width < 2.0 || inner.height < 6.0 {
        return;
    }
    let ch_w = ((inner.width - 1.0) * 0.5).max(1.5);
    let bars = [
        (tr.meter_l.max(tr.peak_hold_l * 0.85), tr.clip_l, inner.x),
        (
            tr.meter_r.max(tr.peak_hold_r * 0.85),
            tr.clip_r,
            inner.x + ch_w + 1.0,
        ),
    ];
    for (level_raw, clipped, x) in bars {
        let lvl = level_raw.clamp(0.0, 1.0);
        if clipped {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(x, inner.y, ch_w, 2.0),
                radius: 0.5,
                color: pal.record,
            });
        }
        let h = (lvl * inner.height).min(inner.height);
        if h > 0.75 {
            let col = if lvl > 0.92 {
                pal.record
            } else if lvl > 0.74 {
                pal.playhead
            } else {
                pal.run
            };
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(x, inner.bottom() - h, ch_w, h),
                radius: 0.75,
                color: col,
            });
        }
    }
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
        (pal.raised, pal.line_strong, pal.ink)
    } else {
        (
            pal.sheet_2.with_alpha(0.55),
            pal.line.with_alpha(0.28),
            pal.muted,
        )
    };
    if active || hovered {
        Elevation::E1Raised.emit(rect, radius::CONTROL, bg, pal, ctx.cmds);
    } else {
        ctx.cmds.push(Command::RoundedRect {
            rect,
            radii: [radius::CONTROL; 4],
            fill: bg,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
    }
    ctx.cmds.push(Command::Outline {
        rect,
        radius: radius::CONTROL,
        width: 0.65,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arranger::{layout_arranger, register_arranger_hits};
    use purloom_ui_core::{HitStack, InputEvent, PointerButton, TextEngine, ThemeCraft, ThemeId};

    #[test]
    fn group_header_instruments_and_4_tracks_never_overlap_and_keep_gap() {
        let vm = crate::snapshot::test_fixture_vm();
        let layout = layout_arranger(Rect::new(0.0, 0.0, 960.0, 600.0), &vm);
        let mut te = TextEngine::bundled_only();
        let inst = vm.tracks.iter().find(|t| t.name == "Instruments").unwrap();
        let row = layout.rows.iter().find(|r| r.track_id == inst.id).unwrap();
        let cnt = format!("{} 轨", inst.child_count);
        let (cnt_w, _) = te.measure(&cnt, &type_scale::CAPTION_10);
        let (title_r, badge_r) = group_header_label_rects(row, cnt_w);

        assert!(
            title_r.right() + 6.0 <= badge_r.x + 0.01,
            "title {title_r:?} must sit >= 6px left of badge {badge_r:?}"
        );
        let mute_x = row.mute_btn.unwrap().x;
        assert!(
            badge_r.right() + 6.0 <= mute_x + 0.01,
            "badge {badge_r:?} must leave >= 6px padding before mute_btn ({mute_x})"
        );
        let (title_w, _) = te.measure(&inst.name, &type_scale::LABEL_12);
        assert!(
            title_w <= title_r.width + 0.5,
            "Instruments ({title_w}px) should fit without truncation in {title_r:?}"
        );
    }

    #[test]
    fn smart_clip_zones_classify_edges_fades_loop_move_and_time_select() {
        let cr = Rect::new(100.0, 40.0, 180.0, 46.0);
        assert_eq!(
            hit_smart_clip_zone(cr, Point::new(102.0, 62.0), 0.0, 0.0),
            SmartClipZone::TrimLeft
        );
        assert_eq!(
            hit_smart_clip_zone(cr, Point::new(278.0, 62.0), 0.0, 0.0),
            SmartClipZone::TrimRight
        );
        assert_eq!(
            hit_smart_clip_zone(cr, Point::new(108.0, 60.0), 0.0, 0.0),
            SmartClipZone::FadeIn
        );
        assert_eq!(
            hit_smart_clip_zone(cr, Point::new(272.0, 60.0), 0.0, 0.0),
            SmartClipZone::FadeOut
        );
        assert_eq!(
            hit_smart_clip_zone(cr, Point::new(190.0, 42.5), 0.0, 0.0),
            SmartClipZone::LoopBrace
        );
        assert_eq!(
            hit_smart_clip_zone(cr, cr.center(), 0.0, 0.0),
            SmartClipZone::Move
        );
        assert_eq!(
            hit_smart_clip_zone(cr, Point::new(190.0, 76.0), 0.0, 0.0),
            SmartClipZone::TimeSelect
        );
    }

    #[test]
    fn clip_loop_dividers_and_snap_guides_render_without_panic() {
        let mut vm = crate::snapshot::test_fixture_vm();
        if let Some(c) = vm.clips.first_mut() {
            c.fade_in_ticks = 960.0;
            c.fade_out_ticks = 960.0;
            c.loop_enabled = true;
            c.loop_bars = 2.0;
        }
        let layout = layout_arranger(Rect::new(0.0, 0.0, 960.0, 600.0), &vm);
        let &(cid, cr) = layout.clip_rects.first().unwrap();
        let mut hits = HitStack::new();
        register_arranger_hits(&layout, &mut hits);
        let mut input = InputState::new();
        let _ = input.handle(
            InputEvent::PointerDown {
                pos: cr.center(),
                button: PointerButton::Primary,
                mods: Default::default(),
                time: 0.1,
            },
            &hits,
        );
        let _ = input.handle(
            InputEvent::PointerMove {
                pos: Point::new(cr.center().x + 20.0, cr.center().y),
                time: 0.12,
            },
            &hits,
        );
        assert!(input.is_dragging(ID_CLIP_BASE.child(cid)));

        let theme = ThemeId::Day;
        let pal = *theme.palette();
        let craft = ThemeCraft::for_theme(theme);
        let mut te = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::with_palette(theme, &pal, &craft, &mut te, &mut cmds);
        paint_rows_and_clips(&mut ctx, &layout, &vm, &input, false);
        assert!(!cmds.is_empty());
    }
}
