//! Night-grade Mixer Console (`04_mix_night.png`): crisp vertical channel strips
//! (track color top bar, name, routing, insert slots, FX/Room/Pan mini knobs, vertical dB fader
//! + scale ticks + dual stereo peak meter, numeric dB + peak, M/S/Arm) + Master + Loudness LUFS.

use purloom_gfx::{Color, Command, HighFreqOverlay, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
    ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_knob, draw_track_msr, draw_vertical_fader, draw_well, FaderSpec, KnobSpec, KnobStyle,
    MsrSlot, PaintCtx, StereoMeterSpec, TrackMsrState, WidgetState,
};

use crate::snapshot::{StudioViewModel, TrackKindVm, TrackVm};

pub const ID_MIX_STRIP_BASE: WidgetId = WidgetId::named("mix.strip");
pub const ID_MIX_FADER_BASE: WidgetId = WidgetId::named("mix.fader");
pub const ID_MIX_FX_BASE: WidgetId = WidgetId::named("mix.fx");
pub const ID_MIX_ROOM_BASE: WidgetId = WidgetId::named("mix.room");
pub const ID_MIX_PAN_BASE: WidgetId = WidgetId::named("mix.pan");
pub const ID_MIX_MUTE_BASE: WidgetId = WidgetId::named("mix.mute");
pub const ID_MIX_SOLO_BASE: WidgetId = WidgetId::named("mix.solo");
pub const ID_MIX_ARM_BASE: WidgetId = WidgetId::named("mix.arm");
pub const ID_MIX_METER_BASE: WidgetId = WidgetId::named("mix.meter");
pub const ID_MIX_INSERT_BASE: WidgetId = WidgetId::named("mix.insert");
pub const ID_MIX_SCROLL_AREA: WidgetId = WidgetId::named("mix.scroll");
pub const ID_MIX_MASTER_METER: WidgetId = WidgetId::named("mix.master_meter");

#[derive(Clone, Copy, Debug)]
pub struct ChannelStripLayout {
    pub track_id: u64,
    pub rect: Rect,
    pub fader_rect: Rect,
    pub meter_rect: Rect,
    pub fx_rect: Option<Rect>,
    pub room_rect: Option<Rect>,
    pub pan_rect: Rect,
    pub mute_rect: Rect,
    pub solo_rect: Rect,
    pub arm_rect: Rect,
    pub insert_rects: [(u64, Rect); 3],
    pub insert_count: u8,
}

#[derive(Clone, Debug)]
pub struct MixerLayout {
    pub strips: Vec<ChannelStripLayout>,
    pub strips_clip: Rect,
    pub loudness_rect: Rect,
}

pub fn layout_mixer(body: Rect, vm: &StudioViewModel) -> MixerLayout {
    // Structural mixer order: children before their Group bus, then standalone tracks, Return, Master.
    let mut strip_tracks: Vec<&TrackVm> = Vec::with_capacity(vm.tracks.len());
    for tr in &vm.tracks {
        if matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master) {
            continue;
        }
        if tr.kind == TrackKindVm::Group {
            for child in &vm.tracks {
                if child.parent_group == Some(tr.id)
                    && !strip_tracks.iter().any(|s| s.id == child.id)
                {
                    strip_tracks.push(child);
                }
            }
            if !strip_tracks.iter().any(|s| s.id == tr.id) {
                strip_tracks.push(tr);
            }
        } else if tr.parent_group.is_none() && !strip_tracks.iter().any(|s| s.id == tr.id) {
            strip_tracks.push(tr);
        }
    }
    for tr in &vm.tracks {
        if !matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master)
            && !strip_tracks.iter().any(|s| s.id == tr.id)
        {
            strip_tracks.push(tr);
        }
    }
    for tr in &vm.tracks {
        if tr.kind == TrackKindVm::Return && !strip_tracks.iter().any(|s| s.id == tr.id) {
            strip_tracks.push(tr);
        }
    }
    for tr in &vm.tracks {
        if tr.kind == TrackKindVm::Master && !strip_tracks.iter().any(|s| s.id == tr.id) {
            strip_tracks.push(tr);
        }
    }

    let count = strip_tracks.len().max(1);
    let loudness_w = 100.0;
    let gap = 5.0;
    let strips_clip = Rect::new(
        body.x,
        body.y,
        (body.width - loudness_w - 6.0).max(60.0),
        body.height,
    );
    let avail_w = (strips_clip.width - gap * count.saturating_sub(1) as f32).max(60.0);
    let sw = (avail_w / count as f32).clamp(58.0, 118.0);
    let total_w = sw * count as f32 + gap * count.saturating_sub(1) as f32;
    let max_scroll = (total_w - strips_clip.width).max(0.0);
    let scroll_x = vm.mixer_scroll_x.clamp(0.0, max_scroll);

    let mut strips = Vec::with_capacity(count);
    let mut x = body.x - scroll_x;
    for tr in strip_tracks {
        let r = Rect::new(x, body.y, sw, body.height);
        let knob_y = r.y + if vm.mixer_show_inserts { 106.0 } else { 48.0 };
        let show_sends = vm.mixer_show_sends && !matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master);
        let (fx_rect, room_rect, pan_rect) = if show_sends {
            let kw = ((r.width - 12.0) / 3.0).max(15.0);
            (
                Some(Rect::new(r.x + 6.0, knob_y, kw, 32.0)),
                Some(Rect::new(r.x + 6.0 + kw, knob_y, kw, 32.0)),
                Rect::new(r.x + 6.0 + kw * 2.0, knob_y, kw, 32.0),
            )
        } else {
            (None, None, Rect::new(r.x + 6.0, knob_y, 26.0, 32.0))
        };
        let fader_top = knob_y + 40.0;
        let msr_h = 20.0;
        let num_h = 18.0;
        let fader_h = (r.bottom() - fader_top - msr_h - num_h - 10.0).max(52.0);
        let fader_rect = Rect::new(r.x + 2.0, fader_top, (r.width - 20.0).max(34.0), fader_h);
        let meter_rect = Rect::new(
            r.right() - 16.0,
            fader_top + 4.0,
            10.0,
            (fader_h - 8.0).max(20.0),
        );
        let msr_y = r.bottom() - msr_h - 4.0;
        let btn_w = ((r.width - 12.0 - 10.0) / 3.0).clamp(12.0, 16.0);
        let btn_gap = 5.0;
        let mute_rect = Rect::new(r.x + 6.0, msr_y, btn_w, 16.0);
        let solo_rect = Rect::new(mute_rect.right() + btn_gap, msr_y, btn_w, 16.0);
        let arm_rect = Rect::new(solo_rect.right() + btn_gap, msr_y, btn_w, 16.0);

        let mut insert_rects = [(0u64, Rect::ZERO); 3];
        let mut insert_count = 0u8;
        if vm.mixer_show_inserts {
            for (idx, slot) in insert_rects
                .iter_mut()
                .enumerate()
                .take(tr.inserts.len().min(3))
            {
                let dev_id = tr
                    .insert_states
                    .get(idx)
                    .map_or(tr.id * 100 + idx as u64 + 1, |&(did, _, _)| did);
                let ir = Rect::new(
                    r.x + 6.0,
                    r.y + 42.0 + idx as f32 * 19.0,
                    r.width - 12.0,
                    16.0,
                );
                *slot = (dev_id, ir);
                insert_count += 1;
            }
        }

        strips.push(ChannelStripLayout {
            track_id: tr.id,
            rect: r,
            fader_rect,
            meter_rect,
            fx_rect,
            room_rect,
            pan_rect,
            mute_rect,
            solo_rect,
            arm_rect,
            insert_rects,
            insert_count,
        });
        x += sw + gap;
    }

    let loudness_rect = Rect::new(
        (body.right() - loudness_w).max(strips_clip.right() + 4.0),
        body.y,
        loudness_w,
        body.height,
    );
    MixerLayout {
        strips,
        strips_clip,
        loudness_rect,
    }
}

pub fn register_mixer_hits(layout: &MixerLayout, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(ID_MIX_SCROLL_AREA, layout.strips_clip, Sense::SCROLL)
            .layer(ZLayer::Base),
    );
    hits.add(
        HitRegion::new(ID_MIX_MASTER_METER, layout.loudness_rect, Sense::CLICK)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
    hits.push_clip(layout.strips_clip);
    for st in &layout.strips {
        // Carve small knobs & M/S/Arm slop zones out of ID_MIX_STRIP_BASE so slop hits are never shadowed.
        let header_strip = Rect::new(st.rect.x, st.rect.y, st.rect.width, 40.0);
        hits.add(
            HitRegion::new(
                ID_MIX_STRIP_BASE.child(st.track_id),
                header_strip,
                Sense::CLICK | Sense::FOCUS,
            )
            .layer(ZLayer::Base),
        );
        let num_y = st.fader_rect.bottom() + 2.0;
        let num_h = (st.mute_rect.y - SMALL_TARGET_SLOP - num_y).max(0.0);
        if num_h > 2.0 {
            hits.add(
                HitRegion::new(
                    ID_MIX_STRIP_BASE.child(st.track_id),
                    Rect::new(st.rect.x, num_y, st.rect.width, num_h),
                    Sense::CLICK,
                )
                .layer(ZLayer::Base),
            );
        }

        for &(dev_id, ir) in &st.insert_rects[..usize::from(st.insert_count)] {
            hits.add(
                HitRegion::new(ID_MIX_INSERT_BASE.child(dev_id), ir, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
            );
        }

        hits.add(
            HitRegion::new(
                ID_MIX_FADER_BASE.child(st.track_id),
                st.fader_rect,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
        hits.add(
            HitRegion::new(
                ID_MIX_METER_BASE.child(st.track_id),
                st.meter_rect,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .auto_slop(),
        );
        if let Some(fr) = st.fx_rect {
            hits.add(
                HitRegion::new(
                    ID_MIX_FX_BASE.child(st.track_id),
                    fr,
                    Sense::CLICK | Sense::DRAG | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs)
                .slop(SMALL_TARGET_SLOP),
            );
        }
        if let Some(rr) = st.room_rect {
            hits.add(
                HitRegion::new(
                    ID_MIX_ROOM_BASE.child(st.track_id),
                    rr,
                    Sense::CLICK | Sense::DRAG | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs)
                .slop(SMALL_TARGET_SLOP),
            );
        }
        hits.add(
            HitRegion::new(
                ID_MIX_PAN_BASE.child(st.track_id),
                st.pan_rect,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs)
            .slop(SMALL_TARGET_SLOP),
        );
        for (id, r) in [
            (ID_MIX_MUTE_BASE.child(st.track_id), st.mute_rect),
            (ID_MIX_SOLO_BASE.child(st.track_id), st.solo_rect),
            (ID_MIX_ARM_BASE.child(st.track_id), st.arm_rect),
        ] {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
            );
        }
    }
    hits.pop_clip();
}

pub fn paint_mixer(
    ctx: &mut PaintCtx<'_>,
    body: Rect,
    layout: &MixerLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    paint_mixer_with_overlay(ctx, body, layout, vm, input, None);
}

pub(crate) fn paint_mixer_with_overlay(
    ctx: &mut PaintCtx<'_>,
    _body: Rect,
    layout: &MixerLayout,
    vm: &StudioViewModel,
    input: &InputState,
    mut overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::PushClip(layout.strips_clip));
    for st in &layout.strips {
        let Some(tr) = vm.tracks.iter().find(|t| t.id == st.track_id) else {
            continue;
        };
        paint_channel_strip(
            ctx,
            st,
            tr,
            vm,
            vm.selected_track_id == tr.id,
            input,
            overlay.as_deref_mut(),
        );
    }
    ctx.cmds.push(Command::PopClip);

    // Dedicated Loudness (`响度`) BS.1770 LUFS + True Peak strip on far right
    let lr = layout.loudness_rect;
    ctx.cmds.push(Command::RoundedRect {
        rect: lr,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    ctx.text.draw_label(
        "响度",
        &type_scale::LABEL_12,
        Rect::new(lr.x + 8.0, lr.y + 8.0, lr.width - 16.0, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "综合",
        &type_scale::CAPTION_10,
        Rect::new(lr.x + 8.0, lr.y + 26.0, lr.width - 16.0, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let lufs_txt = if vm.master_lufs <= -59.5 {
        "-inf LUFS".to_owned()
    } else {
        format!("{:.1} LUFS", vm.master_lufs)
    };
    ctx.text.draw_label(
        &lufs_txt,
        &type_scale::READOUT_11,
        Rect::new(lr.x + 8.0, lr.y + 42.0, lr.width - 16.0, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    let bar_top = lr.y + 68.0;
    let bar_h = (lr.bottom() - bar_top - 64.0).max(48.0);
    let lufs_rect = Rect::new(lr.x + 8.0, bar_top, lr.width - 16.0, bar_h);
    let bar_w = 5.0_f32.min(lufs_rect.width * 0.25).max(3.5);
    let bar = Rect::new(lufs_rect.x + 2.0, lufs_rect.y, bar_w, lufs_rect.height);
    draw_well(bar, radius::CHIP * 0.5, None, pal, ctx.cmds);

    let lufs_to_norm = |lufs: f32| ((lufs + 42.0) / 42.0).clamp(0.0, 1.0);
    let lvl = lufs_to_norm(vm.master_lufs);
    let target_n = lufs_to_norm(vm.lufs_target);
    if lvl > 0.01 {
        let fill_color = if vm.master_lufs > vm.lufs_target + 1.5 {
            pal.playhead
        } else {
            pal.run
        };
        let fill_h = bar.height * lvl;
        let fill_r = Rect::new(bar.x, bar.bottom() - fill_h, bar.width, fill_h);
        if let Some(ov) = overlay {
            ov.push_meter_bar(fill_r, fill_color);
        } else {
            ctx.cmds.push(Command::Rect {
                rect: fill_r,
                radius: 1.5,
                color: fill_color,
            });
        }
    }
    let ty = bar.bottom() - target_n * bar.height;
    ctx.cmds.push(Command::Line {
        from: Point::new(bar.x - 2.0, ty),
        to: Point::new(bar.right() + 4.0, ty),
        width: 1.5,
        color: pal.ink,
    });
    let target_lbl = format!("目标 {:.0}", vm.lufs_target);
    let target_rect = Rect::new(
        bar.right() + 6.0,
        (ty - 7.0).clamp(lufs_rect.y, (lufs_rect.bottom() - 14.0).max(lufs_rect.y)),
        (lufs_rect.right() - (bar.right() + 6.0) - 2.0).max(0.0),
        14.0,
    );
    ctx.text.draw_label(
        &target_lbl,
        &type_scale::CAPTION_10,
        target_rect,
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    let bot_y = lr.bottom() - 58.0;
    let short_val = if vm.short_lufs <= -59.5 {
        if vm.momentary_lufs <= -59.5 {
            "-inf".to_owned()
        } else {
            format!("M {:.1}", vm.momentary_lufs)
        }
    } else {
        format!("{:.1}", vm.short_lufs)
    };
    ctx.text.draw_label(
        "短期",
        &type_scale::CAPTION_10,
        Rect::new(lr.x + 8.0, bot_y, lr.width - 16.0, 12.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &short_val,
        &type_scale::MONO_10_5,
        Rect::new(lr.x + 8.0, bot_y + 13.0, lr.width - 16.0, 13.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "真峰值",
        &type_scale::CAPTION_10,
        Rect::new(lr.x + 8.0, bot_y + 29.0, lr.width - 16.0, 12.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let tp_txt = if vm.true_peak_db <= -59.5 {
        "-inf dBTP".to_owned()
    } else {
        format!("{:.1} dBTP", vm.true_peak_db)
    };
    ctx.text.draw_label(
        &tp_txt,
        &type_scale::MONO_10_5,
        Rect::new(lr.x + 8.0, bot_y + 42.0, lr.width - 16.0, 13.0),
        TextAlign::Start,
        if vm.master_clip_l || vm.master_clip_r {
            pal.record
        } else {
            pal.sub
        },
        ctx.cmds,
    );
}

fn paint_channel_strip(
    ctx: &mut PaintCtx<'_>,
    st: &ChannelStripLayout,
    tr: &TrackVm,
    vm: &StudioViewModel,
    selected: bool,
    input: &InputState,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let r = st.rect;
    let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
    ctx.cmds.push(Command::RoundedRect {
        rect: r,
        radii: [radius::CARD; 4],
        fill: if selected { pal.sheet_3 } else { pal.sheet_2 },
        border_width: if selected { 1.5 } else { 1.0 },
        border_color: if selected { pal.select } else { pal.line },
    });

    // Top 2.5px track color bar
    ctx.cmds.push(Command::RoundedRect {
        rect: Rect::new(r.x + 1.0, r.y + 1.0, r.width - 2.0, 2.5),
        radii: [radius::CARD, radius::CARD, 0.0, 0.0],
        fill: tcol,
        border_width: 0.0,
        border_color: Color::TRANSPARENT,
    });

    // Track name & routing
    ctx.text.draw_label(
        &tr.name,
        &type_scale::LABEL_12,
        Rect::new(r.x + 7.0, r.y + 7.0, r.width - 14.0, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    if vm.mixer_show_io {
        let route_txt = format!("→ {}", tr.routing_label);
        ctx.text.draw_label(
            &route_txt,
            &type_scale::CAPTION_10,
            Rect::new(r.x + 7.0, r.y + 22.0, r.width - 14.0, 14.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    // Insert slots (up to 3)
    if vm.mixer_show_inserts {
        let sel_dev_idx = vm
            .devices
            .iter()
            .position(|d| d.id == vm.selected_device_id);
        let sel_dev_name = vm.selected_device().map(|d| d.name.as_str());
        for (idx, ins) in tr.inserts.iter().take(3).enumerate() {
            let (dev_id, enabled) = tr
                .insert_states
                .get(idx)
                .map_or((tr.id * 100 + idx as u64 + 1, true), |&(did, _, en)| (did, en));
            let ir = Rect::new(
                r.x + 6.0,
                r.y + 42.0 + idx as f32 * 19.0,
                r.width - 12.0,
                16.0,
            );
            let hovered_ins = input.hovered() == Some(ID_MIX_INSERT_BASE.child(dev_id));
            let highlight =
                selected && (sel_dev_idx == Some(idx) || sel_dev_name == Some(ins.as_str()));
            if highlight || hovered_ins {
                ctx.cmds.push(Command::RoundedRect {
                    rect: ir,
                    radii: [3.0; 4],
                    fill: if highlight {
                        pal.select.with_alpha(0.14)
                    } else {
                        pal.sheet_3
                    },
                    border_width: 1.0,
                    border_color: if highlight { pal.select } else { pal.line },
                });
            }
            ctx.text.draw_label(
                ins,
                &type_scale::CAPTION_10,
                ir.inflate_xy(-4.0, 0.0),
                TextAlign::Start,
                if !enabled {
                    pal.muted
                } else if highlight {
                    pal.ink
                } else {
                    pal.sub
                },
                ctx.cmds,
            );
        }
    }

    // Divider above FX / Room / Pan mini knobs
    let knob_y = st.pan_rect.y;
    ctx.cmds.push(Command::Line {
        from: Point::new(r.x + 6.0, knob_y - 4.0),
        to: Point::new(r.right() - 6.0, knob_y - 4.0),
        width: 1.0,
        color: pal.line,
    });

    if let Some(fr) = st.fx_rect {
        let spec = KnobSpec::new(tr.fx_send, tcol)
            .style(KnobStyle::Mini)
            .readout("FX");
        let _ = draw_knob(
            ctx,
            fr,
            &spec,
            WidgetState::from_input(ID_MIX_FX_BASE.child(tr.id), input),
        );
    }
    if let Some(rr) = st.room_rect {
        let spec = KnobSpec::new(tr.room_send, tcol)
            .style(KnobStyle::Mini)
            .readout("Room");
        let _ = draw_knob(
            ctx,
            rr,
            &spec,
            WidgetState::from_input(ID_MIX_ROOM_BASE.child(tr.id), input),
        );
    }
    let pan_spec = KnobSpec::new((tr.pan + 1.0) * 0.5, tcol)
        .bipolar(true)
        .style(KnobStyle::Mini)
        .readout("Pan");
    let _ = draw_knob(
        ctx,
        st.pan_rect,
        &pan_spec,
        WidgetState::from_input(ID_MIX_PAN_BASE.child(tr.id), input),
    );

    // Vertical dB fader with scale ticks + Dual stereo peak meter (HighFreqOverlay fast path)
    let fader_state = WidgetState::from_input(ID_MIX_FADER_BASE.child(tr.id), input);
    let _ = draw_vertical_fader(
        ctx,
        st.fader_rect,
        &FaderSpec {
            db: tr.gain_db,
            accent: tcol,
            show_ticks: true,
            readout: None,
        },
        fader_state,
    );

    let m_mul = if tr.mute { 0.08 } else { 1.0 };
    let is_master = tr.kind == TrackKindVm::Master;
    let peak_l = if is_master && vm.master_peak_hold_l > 0.0 {
        vm.master_peak_hold_l
    } else if tr.peak_hold_l > 0.0 {
        tr.peak_hold_l
    } else {
        (tr.meter_l * 1.06).min(0.95)
    };
    let peak_r = if is_master && vm.master_peak_hold_r > 0.0 {
        vm.master_peak_hold_r
    } else if tr.peak_hold_r > 0.0 {
        tr.peak_hold_r
    } else {
        (tr.meter_r * 1.04).min(0.95)
    };
    let clip_l = tr.clip_l || (is_master && vm.master_clip_l);
    let clip_r = tr.clip_r || (is_master && vm.master_clip_r);

    let meter_spec = StereoMeterSpec {
        left: tr.meter_l * m_mul,
        right: tr.meter_r * m_mul,
        peak_left: peak_l * m_mul,
        peak_right: peak_r * m_mul,
        clip_left: clip_l,
        clip_right: clip_r,
    };
    if let Some(ov) = overlay {
        emit_stereo_meter_troughs(st.meter_rect, pal, ctx.cmds);
        emit_stereo_meter_overlay(st.meter_rect, meter_spec, pal, ov);
    } else {
        purloom_widgets::draw_stereo_meter(st.meter_rect, meter_spec, pal, ctx.cmds);
    }

    // Numeric dB + peak readout row
    let num_y = st.fader_rect.bottom() + 2.0;
    let db_str = format!("{:.1}", tr.gain_db);
    ctx.text.draw_label(
        &db_str,
        &type_scale::MONO_10_5,
        Rect::new(r.x + 6.0, num_y, r.width * 0.52, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let pk_str = if tr.mute {
        "—".to_owned()
    } else if tr.peak_db <= -59.5 {
        "-inf".to_owned()
    } else {
        format!("{:.1}", tr.peak_db)
    };
    ctx.text.draw_label(
        &pk_str,
        &type_scale::CAPTION_10,
        Rect::new(r.x + r.width * 0.45, num_y, r.width * 0.48, 16.0),
        TextAlign::End,
        if clip_l || clip_r { pal.record } else { pal.muted },
        ctx.cmds,
    );

    // Bottom M / S / Arm buttons
    let msr_r = Rect::new(
        st.mute_rect.x,
        st.mute_rect.y,
        (st.arm_rect.right() - st.mute_rect.x).max(36.0),
        16.0,
    );
    let msr_hovered = if input.hovered() == Some(ID_MIX_MUTE_BASE.child(tr.id)) {
        Some(MsrSlot::Mute)
    } else if input.hovered() == Some(ID_MIX_SOLO_BASE.child(tr.id)) {
        Some(MsrSlot::Solo)
    } else if input.hovered() == Some(ID_MIX_ARM_BASE.child(tr.id)) {
        Some(MsrSlot::Arm)
    } else {
        None
    };
    let msr_pressed = if input.is_pressed(ID_MIX_MUTE_BASE.child(tr.id)) {
        Some(MsrSlot::Mute)
    } else if input.is_pressed(ID_MIX_SOLO_BASE.child(tr.id)) {
        Some(MsrSlot::Solo)
    } else if input.is_pressed(ID_MIX_ARM_BASE.child(tr.id)) {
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
            auto_open: None,
            hovered: msr_hovered,
            pressed: msr_pressed,
        },
    );
}

fn emit_stereo_meter_troughs(rect: Rect, pal: &purloom_ui_core::Palette, cmds: &mut Vec<Command>) {
    if rect.is_empty() {
        return;
    }
    let gap = 1.5;
    let bar_w = ((rect.width - gap) * 0.5).max(2.0);
    let left_bar = Rect::new(rect.x, rect.y, bar_w, rect.height);
    let right_bar = Rect::new(rect.x + bar_w + gap, rect.y, bar_w, rect.height);
    for bar in [left_bar, right_bar] {
        cmds.push(Command::Rect {
            rect: bar,
            radius: 1.5,
            color: pal.well,
        });
    }
}

fn emit_stereo_meter_overlay(
    rect: Rect,
    spec: StereoMeterSpec,
    pal: &purloom_ui_core::Palette,
    overlay: &mut HighFreqOverlay,
) {
    if rect.is_empty() {
        return;
    }
    let gap = 1.5;
    let bar_w = ((rect.width - gap) * 0.5).max(2.0);
    let left_bar = Rect::new(rect.x, rect.y, bar_w, rect.height);
    let right_bar = Rect::new(rect.x + bar_w + gap, rect.y, bar_w, rect.height);
    for (bar, lvl, pk, clip) in [
        (left_bar, spec.left, spec.peak_left, spec.clip_left),
        (right_bar, spec.right, spec.peak_right, spec.clip_right),
    ] {
        let lvl = lvl.clamp(0.0, 1.0);
        if lvl > 0.005 {
            push_meter_band(bar, 0.0, lvl.min(0.75), pal.run, overlay);
            if lvl > 0.75 {
                push_meter_band(bar, 0.75, lvl.min(0.92), pal.playhead, overlay);
            }
            if lvl > 0.92 {
                push_meter_band(bar, 0.92, lvl, pal.record, overlay);
            }
        }
        let pk = pk.clamp(0.0, 1.0);
        if pk > 0.02 {
            let py = bar.bottom() - pk * bar.height;
            let pk_color = if pk > 0.92 {
                pal.record
            } else if pk > 0.75 {
                pal.playhead
            } else {
                pal.run
            };
            overlay.push_meter_bar(
                Rect::new(bar.x, (py - 1.0).max(bar.y), bar.width, 1.5),
                pk_color,
            );
        }
        if clip {
            overlay.push_meter_bar(Rect::new(bar.x, bar.y, bar.width, 3.0), pal.record);
        }
    }
}

fn push_meter_band(
    bar: Rect,
    from: f32,
    to: f32,
    color: Color,
    overlay: &mut HighFreqOverlay,
) {
    if to <= from {
        return;
    }
    let y1 = bar.bottom() - from * bar.height;
    let y0 = bar.bottom() - to * bar.height;
    overlay.push_meter_bar(Rect::new(bar.x, y0, bar.width, (y1 - y0).max(1.0)), color);
}
