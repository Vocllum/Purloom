//! Track rows, inline automation lanes, D31 clips, and Master row for Arranger.

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, LineCapStyle, LineJoinStyle, PathData, Point, Rect, StrokeStyle,
};
use purloom_ui_core::{radius, type_scale, CursorIcon, Elevation, InputState, TextAlign, PPQ};
use purloom_widgets::{
    clip::draw_clip_in_title_slot, clip_header_height, db_to_fader_norm, draw_icon,
    draw_well_crafted, ClipContent, ClipSpec, Icon, PaintCtx, WidgetState,
};

use crate::arranger::{
    ArrangerLayout, ArrangerRowLayout, ID_ARM_BASE, ID_AUTO_BASE, ID_CLIP_BASE, ID_GAIN_BASE,
    ID_MUTE_BASE, ID_SOLO_BASE, TRACK_HEADER_W,
};
use crate::automation_curve::AutomationPlot;
use crate::snapshot::{ClipKindVm, ClipVm, EditTool, StudioViewModel, TrackKindVm, TrackVm};
use crate::track_identity::{self, TrackIdentity};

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

#[derive(Clone, Copy, Debug)]
pub(crate) struct ClipDragPreview {
    pub clip_id: u64,
    pub zone: SmartClipZone,
    pub guides: [Option<f64>; 2],
    pub slice: Option<f64>,
    pub loop_ticks: Option<i64>,
}

impl SmartClipZone {
    pub(crate) fn cursor(self, dragging: bool) -> CursorIcon {
        match self {
            Self::Move if dragging => CursorIcon::Grabbing,
            Self::Move => CursorIcon::Grab,
            Self::TimeSelect => CursorIcon::Crosshair,
            Self::TrimLeft | Self::TrimRight | Self::FadeIn | Self::FadeOut | Self::LoopBrace => {
                CursorIcon::ResizeEw
            }
        }
    }
}

/// Computes `(title_rect, count_badge_rect)` for a Group track header so the right-aligned
/// track count badge sits cleanly before mute/solo controls and the track title stops at least
/// `6px` to the left of the badge.
pub(crate) fn group_header_label_rects(row: &ArrangerRowLayout, cnt_text_w: f32) -> (Rect, Rect) {
    let title_left = row.identity.right() + track_identity::GAP;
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
    kind: ClipKindVm,
    cr: Rect,
    pos: Point,
    fade_in_px: f32,
    fade_out_px: f32,
) -> SmartClipZone {
    let top_y = cr.y + clip_header_height(cr);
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

    if kind == ClipKindVm::Audio && cr.width > 28.0 {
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

    if kind == ClipKindVm::Audio && cr.width > 28.0 && cr.height >= 24.0 && pos.y <= cr.y + 5.0 {
        return SmartClipZone::LoopBrace;
    }

    if cr.height >= 28.0 && pos.y > cr.y + cr.height * 0.56 {
        SmartClipZone::TimeSelect
    } else {
        SmartClipZone::Move
    }
}

fn loop_marks(
    vm: &StudioViewModel,
    clip: &ClipVm,
    period: i64,
    rect: Rect,
    viewport: Rect,
    px_per_tick: f64,
) -> Vec<f32> {
    if period <= 0
        || period as f64 >= clip.length_ticks
        || !px_per_tick.is_finite()
        || px_per_tick <= 0.
    {
        return Vec::new();
    }
    let Some(clock) = vm.tempo_clock() else {
        return clip_loop_dividers_x(rect, viewport, period as f64 * px_per_tick);
    };
    let start = clip.start_tick.round() as i64;
    let first_frame = clock.frame_at_wide(start);
    let frames = (clock.frame_at_wide(start.saturating_add(period)) - first_frame).max(1);
    let frame_offset = |x: f32| {
        let offset = (f64::from(x - rect.x) / px_per_tick).clamp(0., clip.length_ticks);
        clock.frame_at_wide(start.saturating_add(offset.round() as i64)) - first_frame
    };
    let first = (frame_offset(viewport.x) / frames).max(1);
    let last = frame_offset(viewport.right()) / frames + 1;
    if last - first > (viewport.width / 4.) as i128 + 2 {
        return Vec::new();
    }
    let mut marks = Vec::new();
    let mut prev = 0.;
    for n in first..=last {
        let tick = clock.ceil_tick_at_wide(first_frame + n * frames);
        let dx = ((tick - i128::from(start)) as f64 * px_per_tick) as f32;
        if rect.x + dx > viewport.right() || dx >= rect.width - 2. {
            break;
        }
        if rect.x + dx >= viewport.x && dx - prev >= 4. {
            marks.push(dx);
        }
        prev = dx;
    }
    marks
}

fn clip_loop_dividers_x(rect: Rect, viewport: Rect, period_px: f64) -> Vec<f32> {
    if period_px < 4. || !period_px.is_finite() || period_px >= f64::from(rect.width) {
        return Vec::new();
    }
    let start = f64::from((viewport.x - rect.x).max(0.));
    let end = f64::from((viewport.right().min(rect.right()) - rect.x).max(0.));
    let first = (start / period_px).ceil().max(1.) as i64;
    let last = (end / period_px).floor() as i64;
    (first..=last)
        .map(|n| (n as f64 * period_px) as f32)
        .filter(|dx| *dx < rect.width - 2.)
        .collect()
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

pub(super) fn paint_rows_and_clips(
    guides: &[super::time::BarGuide],
    ctx: &mut PaintCtx<'_>,
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
    dark_scenic_timeline: bool,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::PushClip(layout.body_rect));

    super::time::paint_grid(ctx, layout.timeline_rect, guides, dark_scenic_timeline);

    let body_vp = layout.body_rect;
    let track_selection = vm.track_selection();
    for row in &layout.rows {
        if row.header.bottom() <= body_vp.y || row.header.y >= body_vp.bottom() {
            continue;
        }
        let Some(identity) = TrackIdentity::find(vm, row.track_id) else {
            continue;
        };
        let tr = identity.track;
        if row.is_auto_lane {
            paint_auto_lane(ctx, row, tr, layout, vm, input, dark_scenic_timeline);
            continue;
        }
        let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
        let selected = track_selection.contains(&tr.id);
        let wid = crate::arranger::ID_TRACK_BASE.child(tr.id);
        let surface = if tr.kind == TrackKindVm::Group {
            pal.sheet_2
        } else {
            pal.sheet
        };
        let hdr_fill = if selected {
            surface.mix(pal.select, if ctx.is_dark() { 0.16 } else { 0.09 })
        } else if input.hovered() == Some(wid) {
            surface.mix(pal.select, if ctx.is_dark() { 0.075 } else { 0.045 })
        } else {
            surface
        };
        ctx.cmds.push(Command::Rect {
            rect: row.header,
            radius: 0.0,
            color: hdr_fill,
        });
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
        let number_h = if row.identity.height >= 32.0 {
            row.identity.height * 0.5
        } else {
            row.identity.height
        };
        if row.identity.y >= body_vp.y && row.identity.y + number_h <= body_vp.bottom() {
            identity.paint(ctx, row.identity, selected, input.focus() == Some(wid));
        } else {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(row.identity.x, row.identity.y, 2.5, row.identity.height),
                radius: 1.25,
                color: tcol,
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
            let text_left = row.identity.right() + track_identity::GAP;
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
            if let Some(ar) = row
                .auto_btn
                .filter(|r| r.y >= body_vp.y && r.bottom() <= body_vp.bottom())
            {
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
            if let (Some(mute), Some(arm)) = (
                row.mute_btn
                    .filter(|r| r.y >= body_vp.y && r.bottom() <= body_vp.bottom()),
                row.arm_btn,
            ) {
                let bounds = Rect::new(mute.x, mute.y, arm.right() - mute.x, mute.height);
                let msr =
                    track_identity::msr_state(tr, input, [ID_MUTE_BASE, ID_SOLO_BASE, ID_ARM_BASE]);
                purloom_widgets::draw_track_msr(ctx, bounds, msr);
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
    let clip_surface = if dark_scenic_timeline {
        pal.desk.mix(pal.canvas, 0.15)
    } else {
        pal.canvas
    };
    let px_per_tick = layout.viewport.px_per_tick;
    let snap_grid = arranger_snap_ticks(vm);
    let tl_vp = layout.timeline_rect;
    let clip_selection = vm.clip_selection();
    let labels = super::titles::label_runs(&layout.clip_rects, tl_vp);
    let muted: std::collections::BTreeSet<_> =
        vm.tracks.iter().filter(|t| t.mute).map(|t| t.id).collect();
    for (slot, &(clip_id, cr)) in layout.clip_rects.iter().enumerate() {
        if cr.bottom() <= tl_vp.y
            || cr.y >= tl_vp.bottom()
            || cr.right() <= tl_vp.x
            || cr.x >= tl_vp.right()
        {
            continue;
        }
        if let Some(clip) = layout.matching_clip(vm, slot, clip_id) {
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
            spec.selected = clip_selection.contains(&clip.id);
            spec.muted = clip.muted || muted.contains(&clip.track_id);
            let wid = ID_CLIP_BASE.child(clip.id);
            spec.hovered = input.hovered() == Some(wid);
            let captured = layout.clip_preview.filter(|p| p.clip_id == clip.id);
            let loop_draft = captured.and_then(|p| p.loop_ticks);
            let period = loop_draft.unwrap_or_else(|| clip.loop_ticks());
            let period_px = period as f64 * px_per_tick;
            let audio = clip.kind == ClipKindVm::Audio;
            let looping = audio && (clip.loop_enabled || loop_draft.is_some());
            if audio {
                spec.fade_in_px = (clip.fade_in_ticks * px_per_tick) as f32;
                spec.fade_out_px = (clip.fade_out_ticks * px_per_tick) as f32;
            }
            let loop_divs = if looping {
                loop_marks(vm, clip, period, cr, tl_vp, px_per_tick)
            } else {
                Vec::new()
            };
            spec.loop_dividers_x = &loop_divs;
            draw_clip_in_title_slot(ctx, cr, tl_vp, labels[slot], clip_surface, &spec);

            if looping && cr.width > 20.0 {
                ctx.cmds.push(Command::Rect {
                    rect: Rect::new(cr.x + 4.0, cr.y + 1.0, (cr.width - 8.0).max(0.0), 2.0),
                    radius: 1.0,
                    color: clip_col.with_alpha(0.55),
                });
            }

            let is_dragging = input.is_dragging(wid);
            if (spec.hovered || is_dragging) && cr.width > 16.0 && vm.edit_tool != EditTool::Range {
                if let Some(pos) = input.pointer {
                    if vm.edit_tool == EditTool::Slice && (cr.contains(pos) || captured.is_some()) {
                        let raw_t = layout.viewport.x_to_tick(pos.x).max(0.0);
                        let cut_t = if let Some(cut) = captured.and_then(|p| p.slice) {
                            cut
                        } else if vm.arr_snap_enabled && !input.mods.shift {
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
                        let zone = captured.map_or_else(
                            || {
                                hit_smart_clip_zone(
                                    clip.kind,
                                    cr,
                                    pos,
                                    spec.fade_in_px,
                                    spec.fade_out_px,
                                )
                            },
                            |p| p.zone,
                        );
                        if is_dragging
                            && matches!(zone, SmartClipZone::TrimLeft | SmartClipZone::TrimRight)
                        {
                            continue;
                        }
                        paint_smart_clip_zone_affordance(
                            ctx,
                            cr,
                            zone,
                            pos,
                            spec.fade_in_px,
                            spec.fade_out_px,
                            period_px as f32,
                        );
                    }
                }
            }
        }
    }

    if let Some(preview) = layout.clip_preview {
        paint_snap_alignment_guides(ctx, layout, vm, preview, snap_grid, input.mods.shift);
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
    period_px: f32,
) {
    let pal = ctx.palette;
    let top_y = cr.y + clip_header_height(cr);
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
                rect: Rect::new(
                    cr.x + 1.,
                    cr.y + 1.0,
                    (period_px.min(cr.width) - 2.).max(1.),
                    3.0,
                ),
                radius: 1.5,
                color: pal.select,
            });
            let edge = cr.x + period_px.clamp(1., cr.width - 1.);
            ctx.cmds.push(Command::Line {
                from: Point::new(edge, cr.y + 1.),
                to: Point::new(edge, cr.y + 7.),
                width: 2.,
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
    preview: ClipDragPreview,
    snap_grid: f64,
    fine_shift: bool,
) {
    let pal = ctx.palette;
    for edge_t in preview.guides.into_iter().flatten() {
        let mut aligned_peer = false;
        for other in &vm.clips {
            if other.id == preview.clip_id {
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
    layout: &ArrangerLayout,
    vm: &StudioViewModel,
    input: &InputState,
    dark_scenic_timeline: bool,
) {
    let pal = ctx.palette;
    let body_vp = layout.body_rect;
    let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
    let plot = AutomationPlot::track(row.lane, &layout.viewport, tr);
    let preview = vm
        .arranger_auto_preview
        .filter(|(id, _, _)| *id == tr.id)
        .map(|(_, i, p)| (i, p));
    let hovered = input.pointer.filter(|pos| {
        row.lane.contains(*pos) && input.hovered() == Some(super::ID_AUTO_LANE_BASE.child(tr.id))
    });
    let focus = preview.or_else(|| {
        let i = plot.nearest(&tr.auto_points, hovered?)?;
        Some((i, tr.auto_points[i]))
    });
    let scale = tr.auto_scale();
    let readout = if let Some((_, p)) = focus {
        scale.reading(p.value)
    } else if let Some(pos) = hovered {
        scale.reading(plot.read(pos).1)
    } else if let Some(v) = plot.value_at(&tr.auto_points, vm.playhead_tick) {
        scale.reading(v)
    } else {
        tr.auto_readout.clone()
    };
    let meta = if let Some((index, p)) = focus {
        format!(
            "控制点 {}/{} · {}",
            index + 1,
            tr.auto_points.len(),
            if p.hold { "保持" } else { "线性" }
        )
    } else if hovered.is_some() {
        "单击添加 · 拖动绘制".to_owned()
    } else if tr.auto_source.is_empty() || tr.auto_source == "Automation" {
        if tr.auto_points.is_empty() {
            "尚未写入".to_owned()
        } else {
            format!("{} 个控制点", tr.auto_points.len())
        }
    } else {
        tr.auto_source.clone()
    };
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
    let close = super::ID_AUTO_CLOSE_BASE.child(tr.id);
    let near_close = input.hovered() == Some(close) || input.is_pressed(close);
    if near_close {
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(row.header.x + 7., row.header.y + 6., 20., 20.),
            color: pal.select.with_alpha(0.14),
            radius: 4.,
        });
    }
    draw_icon(
        Icon::ChevronUp,
        Rect::new(row.header.x + 12.0, row.header.y + 11.0, 10.0, 10.0),
        if near_close { pal.ink } else { pal.muted },
        ctx.cmds,
    );
    let label_rect = Rect::new(
        row.header.x + 31.,
        row.header.y + 8.,
        row.header.width - 116.,
        16.,
    );
    if label_rect.y >= body_vp.y && label_rect.bottom() <= body_vp.bottom() {
        ctx.text.draw_label(
            if tr.auto_label.is_empty() {
                "音量"
            } else {
                crate::snapshot::automation_label(&tr.auto_label)
            },
            &type_scale::LABEL_12,
            label_rect,
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    }
    let readout_rect = Rect::new(row.header.right() - 80., row.header.y + 8., 70., 16.);
    if readout_rect.y >= body_vp.y && readout_rect.bottom() <= body_vp.bottom() {
        ctx.text.draw_label(
            &readout,
            &type_scale::READOUT_11,
            readout_rect,
            TextAlign::End,
            if focus.is_some() || hovered.is_some() {
                pal.ink
            } else {
                pal.sub
            },
            ctx.cmds,
        );
    }
    let source_rect = Rect::new(
        label_rect.x,
        row.header.y + 28.,
        row.header.width - 41.,
        14.,
    );
    if source_rect.y >= body_vp.y && source_rect.bottom() <= body_vp.bottom() {
        ctx.text.draw_label(
            &meta,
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
    if !tr.auto_points.is_empty() {
        let samples = plot.preview_samples(&tr.auto_points, preview);
        let mut stroke_p = PathData::new();
        let mut fill_p = PathData::new();
        for (i, sample) in samples.iter().enumerate() {
            let pt = sample.point;
            if i == 0 {
                stroke_p.move_to(pt);
                fill_p.move_to(Point::new(pt.x, row.lane.bottom()));
                fill_p.line_to(pt);
            } else {
                stroke_p.line_to(pt);
                fill_p.line_to(pt);
            }
        }
        if let Some(last) = samples.last() {
            fill_p.line_to(Point::new(last.point.x, row.lane.bottom()));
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
        for sample in samples.into_iter().filter(|s| s.index.is_some()) {
            let pt = plot.ring(sample);
            let hot = focus.is_some_and(|(index, _)| sample.index == Some(index));
            let radius = if hot { 4.5 } else { 3. };
            if hot {
                ctx.cmds.push(Command::Circle {
                    center: pt,
                    radius: 7.,
                    color: auto_col.with_alpha(0.22),
                });
            }
            ctx.cmds.push(Command::Circle {
                center: pt,
                radius,
                color: if hot { auto_col } else { pal.raised },
            });
            ctx.cmds.push(Command::Arc {
                center: pt,
                radius,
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

pub(crate) fn paint_master(ctx: &mut PaintCtx<'_>, layout: &ArrangerLayout, vm: &StudioViewModel) {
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
    let mark = Rect::new(
        mr.x + 6.0,
        mr.y + 6.0,
        track_identity::WIDTH,
        mr.height - 12.0,
    );
    if let Some(track) = master_tr {
        TrackIdentity::master(track).paint(
            ctx,
            mark,
            vm.track_selection().contains(&track.id),
            false,
        );
    } else {
        track_identity::paint_master_mark(ctx, mark);
    }
    let left = mark.right() + track_identity::GAP;
    let master_name = master_tr.map_or("Master", |t| t.name.as_str());
    let master_route = master_tr.map_or("输出 1–2", |t| t.routing_label.as_str());
    let master_gain = format!("{:.1}", master_tr.map_or(0.0, |t| t.gain_db));
    ctx.text.draw_label(
        master_name,
        &type_scale::LABEL_12,
        Rect::new(left, mr.y, 62.0, mr.height),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        master_route,
        &type_scale::CAPTION_10,
        Rect::new(left + 67.0, mr.y, 70.0, mr.height),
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
    fn overlapping_regions_leave_names_only_where_they_are_legible() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.visible_bars = 4;
        vm.arranger_origin_tick = 0.;
        vm.follow_playhead = false;
        vm.playhead_tick = 0.;
        let template = vm.clips[0].clone();
        vm.clips = (0..10)
            .map(|i| ClipVm {
                id: 1000 + i,
                title: format!("Lead {i:02}"),
                start_tick: i as f64 * 240.,
                length_ticks: 1920.,
                ..template.clone()
            })
            .collect();
        for (theme, width, origin) in [
            (ThemeId::Day, 960., 0.),
            (ThemeId::Night, 1280., 480.),
            (ThemeId::Tide, 1920., 960.),
        ] {
            vm.arranger_origin_tick = origin;
            let layout = layout_arranger(Rect::new(0., 0., width, 650.), &vm);
            let (_, last) = *layout.clip_rects.last().unwrap();
            let craft = ThemeCraft::for_theme(theme);
            let mut te = TextEngine::bundled_only();
            let mut cmds = vec![];
            let mut ctx = PaintCtx::new(theme, &craft, &mut te, &mut cmds);
            paint_rows_and_clips(
                &crate::arranger::time::metric_guides(&vm, layout.viewport),
                &mut ctx,
                &layout,
                &vm,
                &InputState::new(),
                false,
            );
            let xs = cmds
                .iter()
                .filter_map(|cmd| match cmd {
                    Command::Mask { x, y, .. }
                        if (*x as f32) >= layout.timeline_rect.x
                            && (*y as f32) >= last.y
                            && (*y as f32) < last.y + 17. =>
                    {
                        Some(*x as f32)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert!(xs.len() >= 4, "{theme:?} {last:?} {xs:?}");
            assert!(
                xs.iter().all(|&x| x >= last.x && x <= last.right()),
                "{theme:?}: {xs:?}; only {last:?} can hold a name"
            );
            let mut hits = HitStack::new();
            register_arranger_hits(&layout, &mut hits);
            assert_eq!(
                hits.hit(last.center(), purloom_ui_core::Sense::CLICK)
                    .unwrap()
                    .id,
                ID_CLIP_BASE.child(1009)
            );
            let first = layout
                .clip_rects
                .iter()
                .find(|(_, r)| r.x >= layout.timeline_rect.x)
                .unwrap();
            assert_eq!(
                hits.hit(
                    Point::new(first.1.x + 2., first.1.center().y),
                    purloom_ui_core::Sense::CLICK
                )
                .unwrap()
                .id,
                ID_CLIP_BASE.child(first.0)
            );
        }
    }

    #[test]
    fn clip_ink_follows_active_selection_not_the_last_multiselect() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let layout = layout_arranger(Rect::new(0.0, 0.0, 1280.0, 980.0), &vm);
        let ids: Vec<_> = layout
            .clip_rects
            .iter()
            .filter(|(_, r)| layout.timeline_rect.contains(r.center()))
            .take(3)
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(ids.len(), 3);
        vm.selected_clip_ids = ids[..2].to_vec();
        let theme = ThemeId::Day;
        let pal = *theme.palette();
        let craft = ThemeCraft::for_theme(theme);
        let mut te = TextEngine::bundled_only();
        for active in [ids[2], 0, ids[0]] {
            vm.selected_clip_id = active;
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::with_palette(theme, &pal, &craft, &mut te, &mut cmds);
            paint_rows_and_clips(
                &crate::arranger::time::metric_guides(&vm, layout.viewport),
                &mut ctx,
                &layout,
                &vm,
                &InputState::new(),
                false,
            );
            let selected = vm.effective_selected_clip_ids();
            for id in &ids {
                let r = layout
                    .clip_rects
                    .iter()
                    .find(|(cid, _)| cid == id)
                    .unwrap()
                    .1;
                let painted = cmds.iter().any(|cmd| {
                    matches!(cmd,Command::Outline{rect,width,color,..}
                    if *rect==r && *color==pal.select && *width>=1.5)
                });
                assert_eq!(painted, selected.contains(id), "active={active} clip={id}");
            }
        }
    }

    #[test]
    fn tabbing_to_track_makes_the_target_visible_before_activation() {
        let vm = crate::snapshot::test_fixture_vm();
        let layout = layout_arranger(Rect::new(0.0, 0.0, 960.0, 600.0), &vm);
        let row = layout
            .rows
            .iter()
            .find(|r| !r.is_auto_lane && r.fold_btn.is_none() && r.track_id != vm.selected_track_id)
            .unwrap();
        let theme = ThemeId::Day;
        let pal = *theme.palette();
        let craft = ThemeCraft::for_theme(theme);
        let mut te = TextEngine::bundled_only();
        let mut input = InputState::new();
        for focused in [false, true] {
            if focused {
                input.set_focus(
                    Some(crate::arranger::ID_TRACK_BASE.child(row.track_id)),
                    &mut Vec::new(),
                );
            }
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::with_palette(theme, &pal, &craft, &mut te, &mut cmds);
            paint_rows_and_clips(
                &crate::arranger::time::metric_guides(&vm, layout.viewport),
                &mut ctx,
                &layout,
                &vm,
                &input,
                false,
            );
            let ring=cmds.iter().any(|cmd|matches!(cmd,Command::Outline{rect,width,color,..} if row.header.contains(rect.center()) && *width>=1.0 && *color==pal.select));
            assert_eq!(ring, focused, "focused={focused}");
        }
    }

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
            hit_smart_clip_zone(ClipKindVm::Audio, cr, Point::new(102.0, 62.0), 0.0, 0.0),
            SmartClipZone::TrimLeft
        );
        assert_eq!(
            hit_smart_clip_zone(ClipKindVm::Audio, cr, Point::new(278.0, 62.0), 0.0, 0.0),
            SmartClipZone::TrimRight
        );
        assert_eq!(
            hit_smart_clip_zone(ClipKindVm::Audio, cr, Point::new(108.0, 60.0), 0.0, 0.0),
            SmartClipZone::FadeIn
        );
        assert_eq!(
            hit_smart_clip_zone(ClipKindVm::Audio, cr, Point::new(272.0, 60.0), 0.0, 0.0),
            SmartClipZone::FadeOut
        );
        assert_eq!(
            hit_smart_clip_zone(ClipKindVm::Audio, cr, Point::new(190.0, 42.5), 0.0, 0.0),
            SmartClipZone::LoopBrace
        );
        assert_eq!(
            hit_smart_clip_zone(ClipKindVm::Audio, cr, cr.center(), 0.0, 0.0),
            SmartClipZone::Move
        );
        assert_eq!(
            hit_smart_clip_zone(ClipKindVm::Audio, cr, Point::new(190.0, 76.0), 0.0, 0.0),
            SmartClipZone::TimeSelect
        );
    }

    #[test]
    fn panned_loop_draws_periods_beyond_the_first_sixty_four_and_suppresses_subpixel_seams() {
        let clip = Rect::new(-10_000., 45., 100_000., 50.);
        let visible = Rect::new(5., 0., 60., 960.);
        assert_eq!(
            clip_loop_dividers_x(clip, visible, 20.),
            [10_020., 10_040., 10_060.]
        );
        assert!(clip_loop_dividers_x(clip, visible, 0.025).is_empty());
        assert!(clip_loop_dividers_x(clip, visible, f64::INFINITY).is_empty());
        assert!(clip_loop_dividers_x(clip, visible, 90_000.).is_empty());
    }

    #[test]
    fn loop_marks_follow_audio_period_when_tempo_changes() {
        use purloom_core::{Command, History, Project, Tempo, TempoMap, Tick};
        let mut project = Project::new();
        let tempo_map = TempoMap::new(
            Tempo::from_bpm(120).unwrap(),
            &[(Tick(960), Tempo::from_bpm(60).unwrap())],
        )
        .unwrap();
        History::new()
            .do_(&mut project, Command::SetTempoMap { tempo_map })
            .unwrap();
        let vm = StudioViewModel::from_project(&project, None);
        let clip = ClipVm {
            length_ticks: 2400.,
            loop_length_ticks: Some(960),
            loop_enabled: true,
            kind: ClipKindVm::Audio,
            ..Default::default()
        };
        let rect = Rect::new(100., 0., 500., 45.);
        assert_eq!(
            loop_marks(&vm, &clip, 960, rect, rect, 500. / 2400.),
            [200., 300., 400.]
        );
        assert_eq!(
            loop_marks(
                &vm,
                &clip,
                960,
                rect,
                Rect::new(375., 0., 95., 45.),
                500. / 2400.
            ),
            [300.]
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
            c.loop_length_ticks = Some(7680);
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
        paint_rows_and_clips(
            &crate::arranger::time::metric_guides(&vm, layout.viewport),
            &mut ctx,
            &layout,
            &vm,
            &input,
            false,
        );
        assert!(!cmds.is_empty());
    }

    #[test]
    fn ocean_waveform_uses_actual_scenic_surface_not_the_frosted_sheet() {
        use purloom_ui_core::wcag_contrast_ratio;
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.clips.truncate(1);
        vm.clips[0].kind = ClipKindVm::Audio;
        vm.clips[0].peaks = vec![(-1.0, 1.0)];
        vm.clips[0].custom_color = Some(Color::rgb(0x3E, 0x82, 0xCE));
        let layout = layout_arranger(Rect::new(0.0, 0.0, 960.0, 600.0), &vm);
        let theme = ThemeId::Tide;
        let craft = ThemeCraft::for_theme(theme);
        for (scenic, body) in [
            (true, Color::rgb(0x35, 0x6C, 0x82)),
            (false, Color::rgb(0xCA, 0xDF, 0xF0)),
        ] {
            let mut text = TextEngine::bundled_only();
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_rows_and_clips(
                &crate::arranger::time::metric_guides(&vm, layout.viewport),
                &mut ctx,
                &layout,
                &vm,
                &InputState::new(),
                scenic,
            );
            let col = cmds
                .iter()
                .find_map(|c| match c {
                    Command::Rect { rect, color, .. }
                        if rect.x > layout.timeline_rect.x
                            && rect.width == 1.0
                            && rect.height > 22.0 =>
                    {
                        Some(*color)
                    }
                    _ => None,
                })
                .expect("waveform");
            let ratio = wcag_contrast_ratio(body.mix(col, col.a), body);
            assert!(ratio >= 3.0, "scenic={scenic} ratio={ratio:.2}");
        }
    }
}
