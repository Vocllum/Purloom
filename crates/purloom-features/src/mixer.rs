//! Night-grade Mixer Console (`04_mix_night.png`): crisp vertical channel strips
//! (track color top bar, name, routing, insert slots, FX/Room/Pan mini knobs, vertical dB fader
//! + scale ticks + dual stereo peak meter, numeric dB + peak, M/S/Arm) + Master + Loudness LUFS.

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
    ZLayer,
};
use purloom_widgets::{
    draw_knob, draw_lufs_meter, draw_stereo_meter, draw_track_msr, draw_vertical_fader, FaderSpec,
    KnobSpec, KnobStyle, LufsMeterSpec, PaintCtx, StereoMeterSpec, TrackMsrState, WidgetState,
};

use crate::snapshot::{StudioViewModel, TrackKindVm, TrackVm};

pub const ID_MIX_STRIP_BASE: WidgetId = WidgetId::named("mix.strip");
pub const ID_MIX_FADER_BASE: WidgetId = WidgetId::named("mix.fader");
pub const ID_MIX_PAN_BASE: WidgetId = WidgetId::named("mix.pan");
pub const ID_MIX_MUTE_BASE: WidgetId = WidgetId::named("mix.mute");
pub const ID_MIX_SOLO_BASE: WidgetId = WidgetId::named("mix.solo");
pub const ID_MIX_ARM_BASE: WidgetId = WidgetId::named("mix.arm");

#[derive(Clone, Copy, Debug)]
pub struct ChannelStripLayout {
    pub track_id: u64,
    pub rect: Rect,
    pub fader_rect: Rect,
    pub meter_rect: Rect,
    pub pan_rect: Rect,
    pub mute_rect: Rect,
    pub solo_rect: Rect,
    pub arm_rect: Rect,
}

#[derive(Clone, Debug)]
pub struct MixerLayout {
    pub strips: Vec<ChannelStripLayout>,
    pub loudness_rect: Rect,
}

pub fn layout_mixer(body: Rect, vm: &StudioViewModel) -> MixerLayout {
    // Figma Night mixer order: children first, then their Group bus (Kick, Snare, Hats, Drums, Bass...)
    let mut strip_tracks: Vec<&TrackVm> = Vec::with_capacity(vm.tracks.len());
    for tr in &vm.tracks {
        if tr.name == "Instruments" || tr.kind == TrackKindVm::Group {
            continue;
        }
        strip_tracks.push(tr);
        if tr.name == "Hats" {
            if let Some(drums) = vm.tracks.iter().find(|t| t.name == "Drums") {
                strip_tracks.push(drums);
            }
        }
    }
    for tr in &vm.tracks {
        if tr.kind == TrackKindVm::Group
            && tr.name != "Instruments"
            && !strip_tracks.iter().any(|s| s.id == tr.id)
        {
            strip_tracks.push(tr);
        }
    }
    let count = strip_tracks.len().max(1);
    let loudness_w = 82.0;
    let gap = 5.0;
    let avail_w = (body.width - loudness_w - gap * count as f32).max(100.0);
    let sw = (avail_w / count as f32).clamp(66.0, 118.0);

    let mut strips = Vec::with_capacity(count);
    let mut x = body.x;
    for tr in strip_tracks {
        let r = Rect::new(x, body.y, sw, body.height);
        let knobs_y = r.y + 108.0;
        let pan_rect = Rect::new(r.right() - 26.0, knobs_y, 22.0, 22.0);
        let fader_top = knobs_y + 38.0;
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
        let mute_rect = Rect::new(r.x + 6.0, msr_y, 18.0, 16.0);
        let solo_rect = Rect::new(mute_rect.right() + 4.0, msr_y, 18.0, 16.0);
        let arm_rect = Rect::new(solo_rect.right() + 4.0, msr_y, 18.0, 16.0);

        strips.push(ChannelStripLayout {
            track_id: tr.id,
            rect: r,
            fader_rect,
            meter_rect,
            pan_rect,
            mute_rect,
            solo_rect,
            arm_rect,
        });
        x += sw + gap;
    }

    let loudness_rect = Rect::new(
        (body.right() - loudness_w).max(x),
        body.y,
        loudness_w,
        body.height,
    );
    MixerLayout {
        strips,
        loudness_rect,
    }
}

pub fn register_mixer_hits(layout: &MixerLayout, hits: &mut HitStack) {
    for st in &layout.strips {
        hits.add(
            HitRegion::new(ID_MIX_STRIP_BASE.child(st.track_id), st.rect, Sense::CLICK)
                .layer(ZLayer::Base),
        );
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
                ID_MIX_PAN_BASE.child(st.track_id),
                st.pan_rect,
                Sense::CLICK | Sense::DRAG,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs)
            .slop(4.0),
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
                    .slop(4.0),
            );
        }
    }
}

pub fn paint_mixer(
    ctx: &mut PaintCtx<'_>,
    _body: Rect,
    layout: &MixerLayout,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    for st in &layout.strips {
        let Some(tr) = vm.tracks.iter().find(|t| t.id == st.track_id) else {
            continue;
        };
        paint_channel_strip(ctx, st, tr, vm.selected_track_id == tr.id, input);
    }

    // Dedicated Loudness (`响度`) LUFS + True Peak strip on far right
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
    let lufs_txt = format!("{:.1} LUFS", vm.master_lufs);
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
    draw_lufs_meter(
        ctx,
        Rect::new(lr.x + 8.0, bar_top, lr.width - 16.0, bar_h),
        &LufsMeterSpec {
            integrated_lufs: vm.master_lufs,
            target_lufs: -14.0,
            target_label: "目标 -14",
        },
    );

    let bot_y = lr.bottom() - 58.0;
    ctx.text.draw_label(
        "短期",
        &type_scale::CAPTION_10,
        Rect::new(lr.x + 8.0, bot_y, lr.width - 16.0, 12.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    let short_txt = format!("{:.1}", vm.short_lufs);
    ctx.text.draw_label(
        &short_txt,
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
    let tp_txt = format!("{:.1} dBTP", vm.true_peak_db);
    ctx.text.draw_label(
        &tp_txt,
        &type_scale::MONO_10_5,
        Rect::new(lr.x + 8.0, bot_y + 42.0, lr.width - 16.0, 13.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
}

fn paint_channel_strip(
    ctx: &mut PaintCtx<'_>,
    st: &ChannelStripLayout,
    tr: &TrackVm,
    selected: bool,
    input: &InputState,
) {
    let pal = ctx.palette;
    let r = st.rect;
    let tcol = tr.hue.color(ctx.theme);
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
        border_color: purloom_gfx::Color::TRANSPARENT,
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
    let route_txt = format!("→ {}", tr.routing_label);
    ctx.text.draw_label(
        &route_txt,
        &type_scale::CAPTION_10,
        Rect::new(r.x + 7.0, r.y + 22.0, r.width - 14.0, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    // Insert slots (up to 3)
    for (idx, ins) in tr.inserts.iter().take(3).enumerate() {
        let ir = Rect::new(
            r.x + 6.0,
            r.y + 42.0 + idx as f32 * 19.0,
            r.width - 12.0,
            16.0,
        );
        let highlight = selected && ins == "Ladder 24";
        if highlight {
            ctx.cmds.push(Command::RoundedRect {
                rect: ir,
                radii: [3.0; 4],
                fill: pal.select.with_alpha(0.14),
                border_width: 1.0,
                border_color: pal.select,
            });
        }
        ctx.text.draw_label(
            ins,
            &type_scale::CAPTION_10,
            ir.inflate_xy(-4.0, 0.0),
            TextAlign::Start,
            if highlight { pal.ink } else { pal.sub },
            ctx.cmds,
        );
    }

    // Divider above FX / Room / Pan mini knobs
    let knob_y = r.y + 106.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(r.x + 6.0, knob_y - 4.0),
        to: Point::new(r.right() - 6.0, knob_y - 4.0),
        width: 1.0,
        color: pal.line,
    });

    let show_sends = !matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master);
    if show_sends {
        let kw = ((r.width - 12.0) / 3.0).max(16.0);
        let items = [
            (tr.fx_send, false, "FX"),
            (tr.room_send, false, "Room"),
            ((tr.pan + 1.0) * 0.5, true, "Pan"),
        ];
        for (i, &(val, bip, lbl)) in items.iter().enumerate() {
            let kr = Rect::new(r.x + 6.0 + i as f32 * kw, knob_y, kw, 32.0);
            let spec = KnobSpec::new(val, tcol)
                .bipolar(bip)
                .style(KnobStyle::Mini)
                .readout(lbl);
            let _ = draw_knob(ctx, kr, &spec, WidgetState::NORMAL);
        }
    } else {
        let kr = Rect::new(r.x + 6.0, knob_y, 26.0, 32.0);
        let spec = KnobSpec::new((tr.pan + 1.0) * 0.5, tcol)
            .bipolar(true)
            .style(KnobStyle::Mini)
            .readout("Pan");
        let _ = draw_knob(ctx, kr, &spec, WidgetState::NORMAL);
    }

    // Vertical dB fader with scale ticks + Dual stereo peak meter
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
    draw_stereo_meter(
        st.meter_rect,
        StereoMeterSpec {
            left: tr.meter_l * m_mul,
            right: tr.meter_r * m_mul,
            peak_left: (tr.meter_l * 1.06 * m_mul).min(0.95),
            peak_right: (tr.meter_r * 1.04 * m_mul).min(0.95),
            clip_left: false,
            clip_right: false,
        },
        pal,
        ctx.cmds,
    );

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
    } else {
        format!("{:.1}", tr.peak_db)
    };
    ctx.text.draw_label(
        &pk_str,
        &type_scale::CAPTION_10,
        Rect::new(r.x + r.width * 0.45, num_y, r.width * 0.48, 16.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    // Bottom M / S / Arm buttons
    let msr_r = Rect::new(r.x + 6.0, st.mute_rect.y, 58.0, 16.0);
    let _ = draw_track_msr(
        ctx,
        msr_r,
        TrackMsrState {
            mute: tr.mute,
            solo: tr.solo,
            arm: tr.arm,
            auto_open: None,
            hovered: None,
            pressed: None,
        },
    );
}
