//! Night-grade Mixer Console (`04_mix_night.png`): crisp vertical channel strips
//! (track color top bar, name, routing, insert slots, FX/Room/Pan mini knobs, vertical dB fader
//! + scale ticks + dual stereo peak meter, numeric dB + peak, M/S/Arm) + Master + Loudness LUFS.

#[path = "mixer_layout.rs"]
mod layout;
use layout::StripMetrics;

use purloom_gfx::{Color, Command, HighFreqOverlay, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign, WidgetId,
    ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_knob, draw_track_msr, draw_vertical_fader, draw_well, FaderSpec, KnobSpec, KnobStyle,
    PaintCtx, StereoMeterSpec, WidgetState,
};

use crate::snapshot::{StudioViewModel, TrackKindVm, TrackVm};
use crate::track_identity::{self, TrackIdentity};

pub const ID_MIX_STRIP_BASE: WidgetId = WidgetId::named("mix.strip");
pub const ID_MIX_GAIN_BASE: WidgetId = WidgetId::named("mix.gain.value");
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
    pub header_rect: Rect,
    pub fader_rect: Rect,
    pub meter_rect: Rect,
    pub fx_rect: Option<Rect>,
    pub room_rect: Option<Rect>,
    pub pan_rect: Rect,
    pub db_rect: Rect,
    pub pk_rect: Rect,
    pub stacked_readout: bool,
    pub mute_rect: Rect,
    pub solo_rect: Rect,
    pub arm_rect: Rect,
    pub insert_rects: [(u64, Rect); 3],
    pub insert_count: u8,
}

#[derive(Clone, Debug)]
pub struct MixerLayout {
    pub strips: Vec<ChannelStripLayout>,
    pub scrollable_count: usize,
    pub strips_clip: Rect,
    pub loudness_rect: Rect,
}

pub(crate) const SYNTH_MASTER_TRACK_ID: u64 = u64::MAX;

fn synth_master_track_vm(vm: &StudioViewModel) -> TrackVm {
    let meter_l = vm.master_peak_hold_l.clamp(0.0, 1.0);
    let meter_r = vm.master_peak_hold_r.clamp(0.0, 1.0);
    TrackVm {
        id: SYNTH_MASTER_TRACK_ID,
        name: "Master".to_owned(),
        kind: TrackKindVm::Master,
        parent_group: None,
        routing_label: "主输出".to_owned(),
        input_label: String::new(),
        sidechain_label: String::new(),
        hue: purloom_ui_core::ClipHue::Slate,
        custom_color: None,
        gain_db: 0.0,
        pan: 0.0,
        fx_send: 0.0,
        room_send: 0.0,
        mute: false,
        solo: false,
        arm: false,
        folded: false,
        auto_open: false,
        auto_label: String::new(),
        auto_target: None,
        auto_source: String::new(),
        auto_readout: String::new(),
        auto_targets: Vec::new(),
        auto_points: Vec::new(),
        meter_l,
        meter_r,
        peak_hold_l: meter_l,
        peak_hold_r: meter_r,
        clip_l: vm.master_clip_l,
        clip_r: vm.master_clip_r,
        peak_db: vm.true_peak_db,
        inserts: Vec::new(),
        insert_states: Vec::new(),
        child_count: 0,
    }
}

pub fn layout_mixer(body: Rect, vm: &StudioViewModel) -> MixerLayout {
    // Structural mixer order: children before their Group bus, then standalone tracks, Return;
    // Master is docked separately beside the Loudness panel outside `strips_clip`.
    let mut scroll_tracks: Vec<&TrackVm> = Vec::with_capacity(vm.tracks.len());
    for tr in &vm.tracks {
        if matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master) {
            continue;
        }
        if tr.kind == TrackKindVm::Group {
            for child in &vm.tracks {
                if child.parent_group == Some(tr.id)
                    && !scroll_tracks.iter().any(|s| s.id == child.id)
                {
                    scroll_tracks.push(child);
                }
            }
            if !scroll_tracks.iter().any(|s| s.id == tr.id) {
                scroll_tracks.push(tr);
            }
        } else if tr.parent_group.is_none() && !scroll_tracks.iter().any(|s| s.id == tr.id) {
            scroll_tracks.push(tr);
        }
    }
    for tr in &vm.tracks {
        if !matches!(tr.kind, TrackKindVm::Return | TrackKindVm::Master)
            && !scroll_tracks.iter().any(|s| s.id == tr.id)
        {
            scroll_tracks.push(tr);
        }
    }
    for tr in &vm.tracks {
        if tr.kind == TrackKindVm::Return && !scroll_tracks.iter().any(|s| s.id == tr.id) {
            scroll_tracks.push(tr);
        }
    }
    let synth_master = (!vm.tracks.iter().any(|tr| tr.kind == TrackKindVm::Master))
        .then(|| synth_master_track_vm(vm));
    let mut master_tracks: Vec<&TrackVm> = vm
        .tracks
        .iter()
        .filter(|tr| tr.kind == TrackKindVm::Master)
        .collect();
    if let Some(m) = synth_master.as_ref() {
        master_tracks.push(m);
    }

    let gap = 1.0;
    let master_gap = 6.0;
    let min_sw = if body.height < 140. { 120. } else { 104. };
    let max_sw = 148.0;

    let scroll_count = scroll_tracks.len();
    let master_count = master_tracks.len();

    let master_w = if master_count > 0 {
        (body.width * 0.30).clamp(132., 144.)
    } else {
        0.0
    };
    let master_total_w = if master_count > 0 {
        master_w * master_count as f32 + gap * master_count.saturating_sub(1) as f32
    } else {
        0.0
    };
    let strips_clip_w = if master_count > 0 {
        (body.width - master_total_w - master_gap).max(48.0)
    } else {
        body.width.max(48.0)
    };
    let strips_clip = Rect::new(body.x, body.y, strips_clip_w, body.height);
    let sw = if scroll_count == 0 {
        min_sw
    } else {
        let fit_all =
            (strips_clip_w - gap * scroll_count.saturating_sub(1) as f32) / scroll_count as f32;
        if fit_all >= min_sw {
            fit_all.clamp(min_sw, max_sw)
        } else {
            // Fit an exact integer number of full channel strips inside `strips_clip` so no
            // half-sliced strip dangles on the right edge before scrolling.
            let vis_count = ((strips_clip_w + gap) / (min_sw + gap)).floor().max(1.0) as usize;
            let exact_w =
                (strips_clip_w - gap * vis_count.saturating_sub(1) as f32) / vis_count as f32;
            exact_w.clamp(min_sw, max_sw)
        }
    };
    let total_scroll_w = sw * scroll_count as f32 + gap * scroll_count.saturating_sub(1) as f32;
    let max_scroll = (total_scroll_w - strips_clip.width).max(0.0);
    let scroll_x = vm.mixer_scroll_x.clamp(0.0, max_scroll);

    let mut strips = Vec::with_capacity(scroll_count + master_count);
    let rhythm = StripMetrics::new(vm, body.height, sw);
    let mut x = body.x - scroll_x;
    for tr in &scroll_tracks {
        let r = Rect::new(x, body.y, sw, body.height);
        strips.push(rhythm.layout(tr, r, vm));
        x += sw + gap;
    }

    let mut master_x = strips_clip.right() + master_gap;
    let mut loudness_rect = Rect::ZERO;
    for tr in &master_tracks {
        let r = Rect::new(master_x, body.y, master_w, body.height);
        let st = rhythm.layout(tr, r, vm);
        if loudness_rect.is_empty() {
            let start = st.header_rect.bottom() + f32::from(st.insert_count) * 20.0;
            let h = (st.fader_rect.y - start - 4.0).clamp(0.0, 96.0);
            loudness_rect = Rect::new(r.x + 4.0, start, r.width - 8.0, h);
        }
        strips.push(st);
        master_x += master_w + gap;
    }
    if loudness_rect.is_empty() {
        loudness_rect = Rect::new(body.right() - 124.0, body.y + 40.0, 120.0, 76.0);
    }

    MixerLayout {
        strips,
        scrollable_count: scroll_count,
        strips_clip,
        loudness_rect,
    }
}

pub fn register_mixer_hits(layout: &MixerLayout, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(ID_MIX_SCROLL_AREA, layout.strips_clip, Sense::SCROLL).layer(ZLayer::Base),
    );
    let split = layout.scrollable_count.min(layout.strips.len());
    hits.push_clip(layout.strips_clip);
    for st in &layout.strips[..split] {
        register_strip_hits(st, hits);
    }
    hits.pop_clip();
    for st in &layout.strips[split..] {
        register_strip_hits(st, hits);
    }
    hits.add(
        HitRegion::new(ID_MIX_MASTER_METER, layout.loudness_rect, Sense::CLICK)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
}

fn register_strip_hits(st: &ChannelStripLayout, hits: &mut HitStack) {
    // Carve small knobs & M/S/Arm slop zones out of ID_MIX_STRIP_BASE so slop hits are never shadowed.
    let header_strip = st.header_rect;
    hits.add(
        HitRegion::new(
            ID_MIX_STRIP_BASE.child(st.track_id),
            header_strip,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base),
    );
    if st.track_id != SYNTH_MASTER_TRACK_ID {
        hits.add(
            HitRegion::new(
                ID_MIX_GAIN_BASE.child(st.track_id),
                st.db_rect,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS | Sense::SCROLL,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
    }
    hits.add(
        HitRegion::new(
            ID_MIX_STRIP_BASE.child(st.track_id),
            st.pk_rect,
            Sense::CLICK,
        )
        .layer(ZLayer::Base),
    );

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
            Sense::CLICK | Sense::DRAG | Sense::FOCUS | Sense::SCROLL,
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
    if !st.pan_rect.is_empty() {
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
    }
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
    let split = layout.scrollable_count.min(layout.strips.len());
    ctx.cmds.push(Command::PushClip(layout.strips_clip));
    for st in &layout.strips[..split] {
        if st.rect.right() <= layout.strips_clip.x + 0.5
            || st.rect.x >= layout.strips_clip.right() - 0.5
        {
            continue;
        }
        let Some(identity) = TrackIdentity::find(vm, st.track_id) else {
            continue;
        };
        let mut clipped_st = *st;
        clipped_st.meter_rect = st.meter_rect.intersect(layout.strips_clip);
        let strip_ov = if clipped_st.meter_rect.is_empty() {
            None
        } else {
            overlay.as_deref_mut()
        };
        paint_channel_strip(ctx, &clipped_st, identity, vm, input, strip_ov);
    }
    ctx.cmds.push(Command::PopClip);

    if split < layout.strips.len() {
        let sep_x = layout.strips_clip.right() + 3.0;
        ctx.cmds.push(Command::Line {
            from: Point::new(sep_x, layout.strips_clip.y),
            to: Point::new(sep_x, layout.strips_clip.bottom()),
            width: 1.0,
            color: pal.line_strong,
        });
        let synth_master = synth_master_track_vm(vm);
        for st in &layout.strips[split..] {
            let identity = match TrackIdentity::find(vm, st.track_id) {
                Some(t) => t,
                None if st.track_id == SYNTH_MASTER_TRACK_ID => {
                    TrackIdentity::master(&synth_master)
                }
                None => continue,
            };
            paint_channel_strip(ctx, st, identity, vm, input, overlay.as_deref_mut());
        }
    }

    let lr = layout.loudness_rect;
    if !lr.is_empty() {
        draw_well(lr, radius::CHIP, Some(pal.well), pal, ctx.cmds);
        let pad_x = 6.0;
        let inner_w = (lr.width - pad_x * 2.0).max(20.0);
        let lufs_txt = if vm.master_lufs <= -59.5 {
            "-inf LUFS".to_owned()
        } else {
            format!("{:.1} LUFS", vm.master_lufs)
        };
        let short_val = if vm.short_lufs <= -59.5 {
            if vm.momentary_lufs <= -59.5 {
                "-inf".to_owned()
            } else {
                format!("{:.1}", vm.momentary_lufs)
            }
        } else {
            format!("{:.1}", vm.short_lufs)
        };
        let tp_txt = if vm.true_peak_db <= -60. {
            "-inf dBTP".to_owned()
        } else {
            format!("{:.1} dBTP", vm.true_peak_db)
        };

        if lr.height < 58.0 {
            let compact = lr.height < 34.0;
            ctx.text.draw_label(
                &lufs_txt,
                &type_scale::MONO_10_5.with_weight(600),
                Rect::new(
                    lr.x + pad_x,
                    lr.y + if compact { 4.0 } else { 2.0 },
                    inner_w,
                    14.0,
                ),
                TextAlign::Center,
                pal.ink,
                ctx.cmds,
            );
            if !compact {
                ctx.text.draw_label(
                    &tp_txt,
                    &type_scale::MONO_10_5.with_size(10.0),
                    Rect::new(lr.x + pad_x, lr.y + 18.0, inner_w, 14.0),
                    TextAlign::Center,
                    if vm.master_clip_l || vm.master_clip_r {
                        pal.record
                    } else {
                        pal.sub
                    },
                    ctx.cmds,
                );
            }
            return;
        }

        ctx.text.draw_label(
            "综合",
            &type_scale::CAPTION_10,
            Rect::new(lr.x + pad_x, lr.y + 4.0, 30.0, 14.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &lufs_txt,
            &type_scale::MONO_10_5,
            Rect::new(
                lr.x + pad_x + 30.0,
                lr.y + 4.0,
                (inner_w - 30.0).max(20.0),
                14.0,
            ),
            TextAlign::End,
            pal.ink,
            ctx.cmds,
        );

        // Row 2: Horizontal target bar (-42..0 LUFS with -14 target notch)
        let bar = Rect::new(lr.x + pad_x, lr.y + 21.0, inner_w, 5.0);
        ctx.cmds.push(Command::Rect {
            rect: bar,
            radius: 1.5,
            color: pal.line.with_alpha(0.45),
        });
        let lufs_to_norm = |lufs: f32| ((lufs + 42.0) / 42.0).clamp(0.0, 1.0);
        let lvl = lufs_to_norm(vm.master_lufs);
        let target_n = lufs_to_norm(vm.lufs_target);
        if lvl > 0.01 {
            let fill_color = if vm.master_lufs > vm.lufs_target + 1.5 {
                pal.playhead
            } else {
                pal.run
            };
            let fill_r = Rect::new(bar.x, bar.y, (bar.width * lvl).min(bar.width), bar.height);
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
        let tx = bar.x + target_n * bar.width;
        ctx.cmds.push(Command::Line {
            from: Point::new(tx, bar.y - 1.5),
            to: Point::new(tx, bar.bottom() + 1.5),
            width: 1.5,
            color: pal.ink,
        });

        // Row 3: Short-Term LUFS + Target
        ctx.text.draw_label(
            &format!("短期 {short_val}"),
            &type_scale::CAPTION_10,
            Rect::new(lr.x + pad_x, lr.y + 29.0, inner_w * 0.54, 13.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &format!("目标 {:.0}", vm.lufs_target),
            &type_scale::CAPTION_10,
            Rect::new(
                lr.x + pad_x + inner_w * 0.54,
                lr.y + 29.0,
                inner_w * 0.46,
                13.0,
            ),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );

        // Row 4: True Peak dBTP
        ctx.text.draw_label(
            "真峰值",
            &type_scale::CAPTION_10,
            Rect::new(lr.x + pad_x, lr.y + 44.0, 38.0, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &tp_txt,
            &type_scale::MONO_10_5,
            Rect::new(
                lr.x + pad_x + 38.0,
                lr.y + 44.0,
                (inner_w - 38.0).max(20.0),
                13.0,
            ),
            TextAlign::End,
            if vm.master_clip_l || vm.master_clip_r {
                pal.record
            } else {
                pal.sub
            },
            ctx.cmds,
        );
    }
}

pub(crate) fn gain_value_id(id: WidgetId, tid: u64) -> bool {
    id == ID_MIX_GAIN_BASE.child(tid) || id == crate::inspector::ID_INSP_GAIN_BASE.child(tid)
}

pub(crate) fn gain_control(id: WidgetId, tid: u64) -> bool {
    id == ID_MIX_FADER_BASE.child(tid)
        || id == crate::arranger::ID_GAIN_BASE.child(tid)
        || gain_value_id(id, tid)
}

pub(crate) fn gain_text(db: f32) -> String {
    if db <= -59.5 {
        "-∞ dB".to_owned()
    } else if db.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else {
        format!("{db:+.1} dB")
    }
}

pub(crate) fn paint_gain(ctx: &mut PaintCtx<'_>, rect: Rect, db: f32, state: WidgetState) {
    let pal = ctx.palette;
    let active = state.pressed || state.focused;
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [5.; 4],
        fill: if active || state.hovered {
            pal.raised
        } else {
            pal.canvas
        },
        border_width: if active { 1.4 } else { 0.8 },
        border_color: if active { pal.select } else { pal.line_strong },
    });
    let size = if rect.height < 18. {
        12.
    } else if rect.width >= 110. {
        16.
    } else {
        14.
    };
    let style = type_scale::READOUT_11.with_size(size).with_weight(600);
    let inner = Rect::new(
        rect.x + 2.,
        rect.y,
        rect.width - 4.,
        if rect.height >= 25. {
            rect.height - 5.
        } else {
            rect.height
        },
    );
    ctx.text.draw_label(
        &gain_text(db),
        &style,
        inner,
        TextAlign::Center,
        pal.ink,
        ctx.cmds,
    );
}

fn paint_channel_strip(
    ctx: &mut PaintCtx<'_>,
    st: &ChannelStripLayout,
    identity: TrackIdentity<'_>,
    vm: &StudioViewModel,
    input: &InputState,
    overlay: Option<&mut HighFreqOverlay>,
) {
    let pal = ctx.palette;
    let r = st.rect;
    let tr = identity.track;
    let selected = vm.track_selection().contains(&tr.id);
    let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
    ctx.cmds.push(Command::RoundedRect {
        rect: r,
        radii: [radius::SHEET; 4],
        fill: if selected { pal.sheet_3 } else { pal.sheet_2 },
        border_width: if selected { 1.5 } else { 1.0 },
        border_color: if selected { pal.select } else { pal.line },
    });

    let wid = ID_MIX_STRIP_BASE.child(tr.id);
    let show_route = st.header_rect.height >= 40.0;
    let label_h = if show_route {
        16.0
    } else {
        st.header_rect.height
    };
    let label_y = if show_route { r.y + 4.0 } else { r.y };
    let cy = label_y + label_h * 0.5;
    let mark = Rect::new(r.x + 5.0, cy - 8.0, track_identity::WIDTH, 16.0);
    identity.paint(ctx, mark, selected, input.focus() == Some(wid));
    let left = mark.right() + 5.0;
    ctx.text.draw_label(
        &tr.name,
        &type_scale::LABEL_12.with_weight(600),
        Rect::new(left, label_y, r.right() - left - 5.0, label_h),
        TextAlign::Start,
        if input.hovered() == Some(wid) {
            pal.select
        } else {
            pal.ink
        },
        ctx.cmds,
    );
    if show_route {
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
        for (idx, &(dev_id, ir)) in st.insert_rects[..usize::from(st.insert_count)]
            .iter()
            .enumerate()
        {
            let ins = &tr.inserts[idx];
            let enabled = tr
                .insert_states
                .get(idx)
                .is_none_or(|(_, _, enabled)| *enabled);
            let hovered_ins = input.hovered() == Some(ID_MIX_INSERT_BASE.child(dev_id));
            let highlight = vm.selected_track_id == tr.id
                && (sel_dev_idx == Some(idx) || sel_dev_name == Some(ins.as_str()));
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

    // Divider above FX / Room / Pan mini knobs (skipped on Master, where BS.1770 LUFS sits)
    if !st.pan_rect.is_empty() {
        let knob_y = st
            .fx_rect
            .map_or(st.pan_rect.y, |fr| fr.y.min(st.pan_rect.y));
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
    }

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

    let mut state = WidgetState::from_input(ID_MIX_GAIN_BASE.child(tr.id), input);
    state.pressed |= fader_state.pressed;
    state.hovered |= fader_state.hovered;
    paint_gain(ctx, st.db_rect, tr.gain_db, state);
    let peak = if tr.mute {
        "—".to_owned()
    } else if tr.peak_db <= -60. {
        "-∞".to_owned()
    } else {
        format!("{:.1}", tr.peak_db)
    };
    let label = if st.stacked_readout {
        format!("峰值  {peak} dB")
    } else {
        peak
    };
    let style = if st.stacked_readout {
        type_scale::LABEL_12
    } else {
        type_scale::LABEL_12.with_size(11.)
    };
    ctx.text.draw_label(
        &label,
        &style,
        st.pk_rect,
        TextAlign::Center,
        if clip_l || clip_r {
            pal.record
        } else {
            pal.sub
        },
        ctx.cmds,
    );

    let state = track_identity::msr_state(
        tr,
        input,
        [ID_MIX_MUTE_BASE, ID_MIX_SOLO_BASE, ID_MIX_ARM_BASE],
    );
    draw_track_msr(ctx, st.msr_bounds(), state);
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
            color: pal.well.mix(pal.line_strong, 0.45),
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

fn push_meter_band(bar: Rect, from: f32, to: f32, color: Color, overlay: &mut HighFreqOverlay) {
    if to <= from {
        return;
    }
    let y1 = bar.bottom() - from * bar.height;
    let y0 = bar.bottom() - to * bar.height;
    overlay.push_meter_bar(Rect::new(bar.x, y0, bar.width, (y1 - y0).max(1.0)), color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};
    use purloom_widgets::TrackMsrState;

    #[test]
    fn master_strip_is_docked_unclipped_outside_strips_clip() {
        let vm = crate::snapshot::test_fixture_vm();
        // 1440x900 Mix preset dock body dimensions: width=824, height=394
        let body = Rect::new(288.0, 422.0, 824.0, 394.0);
        let layout = layout_mixer(body, &vm);

        assert!(layout.scrollable_count < layout.strips.len());
        let master = layout
            .strips
            .iter()
            .skip(layout.scrollable_count)
            .find(|s| s.track_id == 99)
            .expect("docked Master strip");
        assert!(
            master.rect.x >= layout.strips_clip.right() + 4.0,
            "Master ({:?}) must sit outside strips_clip ({:?})",
            master.rect,
            layout.strips_clip
        );
        assert!(
            layout.loudness_rect.x >= master.rect.x
                && layout.loudness_rect.right() <= master.rect.right(),
            "Integrated loudness readout ({:?}) must sit inside pinned Master strip ({:?})",
            layout.loudness_rect,
            master.rect
        );
        assert!(
            master.rect.width >= 120.0,
            "Pinned Master strip width {} should accommodate integrated loudness readout",
            master.rect.width
        );
    }

    #[test]
    fn send_and_pan_knobs_have_width_for_room_plate_pan_and_are_disjoint() {
        let vm = crate::snapshot::test_fixture_vm();
        let body = Rect::new(288.0, 422.0, 824.0, 394.0);
        let layout = layout_mixer(body, &vm);
        let mut text = TextEngine::bundled_only();

        for st in &layout.strips {
            if let (Some(fr), Some(rr)) = (st.fx_rect, st.room_rect) {
                assert!(fr.right() <= rr.x + 0.01, "FX {fr:?} overlaps Room {rr:?}");
                assert!(
                    fr.bottom() <= st.pan_rect.y + 0.01 || rr.right() <= st.pan_rect.x + 0.01,
                    "FX/Room overlap Pan"
                );
                for lbl in ["Room", "Plate"] {
                    let s = purloom_ui_core::TypeStyle {
                        size: 9.0,
                        line_height: 11.5,
                        ..type_scale::READOUT_11
                    };
                    let shaped = text.shape_line(lbl, &s, Some(rr.width));
                    assert!(
                        !shaped.truncated,
                        "send label '{lbl}' truncated inside width {}: '{}'",
                        rr.width, shaped.text
                    );
                }
            }
            if vm
                .tracks
                .iter()
                .any(|t| t.id == st.track_id && t.kind == TrackKindVm::Master)
            {
                assert!(st.pan_rect.is_empty());
                continue;
            }
            let pan_shaped =
                text.shape_line("Pan", &type_scale::READOUT_11, Some(st.pan_rect.width));
            assert!(
                !pan_shaped.truncated,
                "Pan truncated inside width {}",
                st.pan_rect.width
            );
        }
    }

    #[test]
    fn fader_db_and_peak_readout_rects_never_overlap() {
        let vm = crate::snapshot::test_fixture_vm();
        for body in [
            Rect::new(0.0, 0.0, 824.0, 394.0),
            Rect::new(0.0, 0.0, 824.0, 254.0),
            Rect::new(0.0, 0.0, 1304.0, 394.0),
        ] {
            let layout = layout_mixer(body, &vm);
            for st in &layout.strips {
                let horiz_sep = st.db_rect.right() + 4.0 <= st.pk_rect.x + 0.01
                    || st.pk_rect.right() + 4.0 <= st.db_rect.x + 0.01;
                let vert_sep = st.db_rect.bottom() + 4.0 <= st.pk_rect.y + 0.01
                    || st.pk_rect.bottom() + 4.0 <= st.db_rect.y + 0.01;
                assert!(
                    horiz_sep || vert_sep,
                    "db_rect {:?} and pk_rect {:?} need >= 4px gap",
                    st.db_rect,
                    st.pk_rect
                );
                assert!(
                    st.db_rect.y >= st.fader_rect.bottom() - 0.01
                        && st.pk_rect.bottom() <= st.mute_rect.y + 0.01,
                    "readouts escaped between fader and MSR"
                );
            }
        }
    }

    #[test]
    fn loudness_lufs_bar_stays_strictly_above_short_term_label() {
        let vm = crate::snapshot::test_fixture_vm();
        let theme = ThemeId::Night;
        let craft = ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let input = InputState::new();

        for h in [180.0_f32, 254.0, 394.0] {
            let body = Rect::new(0.0, 0.0, 824.0, h);
            let layout = layout_mixer(body, &vm);
            let lr = layout.loudness_rect;
            let short_y = lr.y + 29.0;

            let mut cmds = Vec::new();
            let mut ov = HighFreqOverlay::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_mixer_with_overlay(&mut ctx, body, &layout, &vm, &input, Some(&mut ov));

            for &(bar_r, _) in &ov.meter_bars {
                if bar_r.x >= lr.x && bar_r.right() <= lr.right() && bar_r.y < short_y {
                    assert!(
                        bar_r.bottom() <= short_y,
                        "h={h}: LUFS bar bottom {} overlaps '短期' at y={short_y}",
                        bar_r.bottom()
                    );
                }
            }
        }
    }

    #[test]
    fn mixer_resizing_never_clips_controls_or_places_labels_over_the_fader() {
        let mut vm = crate::snapshot::test_fixture_vm();
        for h in [
            114.0, 128.0, 140.0, 153.0, 178.0, 203.0, 230.0, 244.0, 245.0, 260.0, 278.0, 318.0,
            394.0,
        ] {
            for w in [392.0, 465.0, 824.0] {
                for flags in 0..8 {
                    vm.mixer_show_io = flags & 1 != 0;
                    vm.mixer_show_inserts = flags & 2 != 0;
                    vm.mixer_show_sends = flags & 4 != 0;
                    let body = Rect::new(232.0, 360.0, w, h);
                    let layout = layout_mixer(body, &vm);
                    let master = &layout.strips[layout.scrollable_count];
                    for st in &layout.strips {
                        assert!(
                            st.pk_rect.bottom() <= st.mute_rect.y + 0.001,
                            "h={h} flags={flags} peak label hits mute"
                        );
                        assert!(
                            st.db_rect.y >= st.fader_rect.bottom(),
                            "h={h} flags={flags} gain label hits fader"
                        );
                        assert!(
                            st.mute_rect.bottom() <= body.bottom()
                                && st.meter_rect.bottom() <= st.db_rect.y
                        );
                        assert!(
                            st.fader_rect.height >= if h >= 203.0 { 50.0 } else { 24.0 },
                            "h={h} flags={flags} travel lost: {:?}",
                            st.fader_rect
                        );
                        assert!(
                            (st.fader_rect.y - master.fader_rect.y).abs() <= 0.1,
                            "h={h} faders misaligned"
                        );
                    }
                    assert!(
                        layout.loudness_rect.bottom() <= master.fader_rect.y,
                        "h={h} loudness metering covers gain"
                    );
                    assert!(
                        layout.loudness_rect.x >= master.rect.x
                            && layout.loudness_rect.right() <= master.rect.right()
                    );
                }
            }
        }
    }

    #[test]
    fn mixer_loudness_panel_has_no_invisible_pan_or_insert_controls() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.mixer_show_inserts = true;
        let master = vm
            .tracks
            .iter_mut()
            .find(|tr| tr.kind == TrackKindVm::Master)
            .unwrap();
        master.inserts = vec!["Limiter".into()];
        let layout = layout_mixer(Rect::new(232.0, 230.0, 824.0, 394.0), &vm);
        let st = &layout.strips[layout.scrollable_count];
        let mut hits = HitStack::new();
        register_mixer_hits(&layout, &mut hits);
        assert!(hits.get(ID_MIX_PAN_BASE.child(st.track_id)).is_none());
        assert!(st.insert_rects[..usize::from(st.insert_count)]
            .iter()
            .all(|(_, r)| !r.intersects(layout.loudness_rect)));
        assert_eq!(
            hits.hit(layout.loudness_rect.center(), Sense::CLICK)
                .map(|r| r.id),
            Some(ID_MIX_MASTER_METER)
        );
    }

    #[test]
    fn mixer_mute_solo_arm_hits_match_their_painted_centres() {
        let vm = crate::snapshot::test_fixture_vm();
        let theme = ThemeId::Night;
        let craft = ThemeCraft::for_theme(theme);
        let mut text = TextEngine::bundled_only();
        let mut cmds = Vec::new();
        let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
        for w in [392.0, 824.0, 1304.0] {
            let layout = layout_mixer(Rect::new(80.0, 80.0, w, 254.0), &vm);
            for st in &layout.strips {
                let r = st.msr_bounds();
                let drawn = draw_track_msr(&mut ctx, r, TrackMsrState::default());
                for (hit, paint) in [
                    (st.mute_rect, drawn.mute),
                    (st.solo_rect, drawn.solo),
                    (st.arm_rect, drawn.arm),
                ] {
                    assert!(
                        (hit.center().x - paint.center().x).abs() < 0.001,
                        "hit {hit:?} paint {paint:?}"
                    );
                }
                assert!((r.center().x - st.rect.center().x).abs() < 0.5);
            }
        }
    }
}
