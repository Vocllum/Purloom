//! Left 240px Inspector Sheet (`检查器 | 轨道`): selected clip card + colour swatch,
//! Edit-mode MPE note parameters, clip parameter grid, track I/O, devices list, sends, automation.

#[path = "inspector_sections.rs"]
mod sections;

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, LeftTab, Sense, TextAlign,
    WidgetId, Workspace, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_color_swatch, draw_layout_edit_outline, draw_pill_button, draw_scrub_field,
    draw_segmented_control, draw_select_chip, draw_sheet, PaintCtx, SegmentItem, WidgetState,
};

use crate::snapshot::{ClipKindVm, StudioViewModel, TrackKindVm, ViewMode};

pub const ID_TAB_INSPECTOR: WidgetId = WidgetId::named("inspector.tab.inspector");
pub const ID_TAB_TRACK: WidgetId = WidgetId::named("inspector.tab.track");
pub const ID_CLIP_SWATCH: WidgetId = WidgetId::named("inspector.clip.swatch");
pub const ID_ADD_DEVICE: WidgetId = WidgetId::named("inspector.add_device");
pub const ID_ADD_SEND: WidgetId = WidgetId::named("inspector.add_send");
pub const ID_DEVICE_ROW_BASE: WidgetId = WidgetId::named("inspector.device");
pub const ID_SEND_KNOB_BASE: WidgetId = WidgetId::named("inspector.send");
pub const ID_INSP_CLIP_LOOP: WidgetId = WidgetId::named("inspector.clip.loop");
pub const ID_INSP_CLIP_GAIN: WidgetId = WidgetId::named("inspector.clip.gain");
pub const ID_INSP_CLIP_TRANSPOSE: WidgetId = WidgetId::named("inspector.clip.transpose");
pub const ID_INSP_QUANTIZE: WidgetId = WidgetId::named("inspector.clip.quantize");
pub const ID_INSP_GROOVE: WidgetId = WidgetId::named("inspector.clip.groove");
pub const ID_INSP_IO_IN: WidgetId = WidgetId::named("inspector.track.io_in");
pub const ID_INSP_IO_OUT: WidgetId = WidgetId::named("inspector.track.io_out");
pub const ID_INSP_AUTO_TARGET: WidgetId = WidgetId::named("inspector.track.auto_target");
pub const ID_INSP_AUTO_MODE: WidgetId = WidgetId::named("inspector.track.auto_mode");

#[derive(Clone, Debug, Default)]
pub struct InspectorHits {
    pub tab_rects: [Rect; 2],
    pub swatch_rect: Rect,
    pub device_rows: Vec<(u64, Rect)>,
    pub send_knobs: Vec<(u64, Rect)>,
    pub add_device: Rect,
    pub add_send: Rect,
    pub clip_loop: Rect,
    pub clip_gain: Rect,
    pub clip_transpose: Rect,
    pub quantize_chip: Rect,
    pub groove_field: Rect,
    pub io_in: Rect,
    pub io_out: Rect,
    pub auto_target: Rect,
    pub auto_mode: Rect,
}

pub fn layout_inspector(rect: Rect, vm: &StudioViewModel) -> InspectorHits {
    layout_inspector_for(rect, vm, &Workspace::default())
}

pub(crate) fn layout_inspector_for(
    rect: Rect,
    vm: &StudioViewModel,
    ws: &Workspace,
) -> InspectorHits {
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);
    let half = (inner_w - 6.0) * 0.5;
    let gap3 = 5.0;
    let cw3 = (inner_w - gap3 * 2.0) / 3.0;
    let tab_bar = Rect::new(rect.x + pad, rect.y + 8.0, 124.0, 24.0);
    let tw = (tab_bar.width - 4.0) * 0.5;
    let tab_rects = [
        Rect::new(tab_bar.x + 2.0, tab_bar.y + 2.0, tw, 20.0),
        Rect::new(tab_bar.x + 2.0 + tw, tab_bar.y + 2.0, tw, 20.0),
    ];

    let card_y = tab_bar.bottom() + 10.0;
    let card_r = Rect::new(rect.x + pad, card_y, inner_w, 50.0);
    let swatch_rect = Rect::new(card_r.right() - 32.0, card_r.center().y - 11.0, 22.0, 22.0);

    let mut y = card_r.bottom() + 10.0;
    let mut clip_loop = Rect::ZERO;
    let mut clip_gain = Rect::ZERO;
    let mut clip_transpose = Rect::ZERO;
    let mut quantize_chip = Rect::ZERO;
    let mut groove_field = Rect::ZERO;

    if ws.left_tab == LeftTab::Inspector {
        if vm.view_mode == ViewMode::Edit {
            y += 18.0 + 36.0 * 2.0 + 10.0; // Note section
        }
        // Clip section
        let row2_y = y + 18.0 + 36.0 + 14.0;
        clip_loop = Rect::new(rect.x + pad, row2_y, cw3, 20.0);
        clip_gain = Rect::new(rect.x + pad + (cw3 + gap3), row2_y, cw3, 20.0);
        clip_transpose = Rect::new(rect.x + pad + (cw3 + gap3) * 2.0, row2_y, cw3, 20.0);
        let q_y = y + 18.0 + 36.0 * 2.0 + 14.0;
        quantize_chip = Rect::new(rect.x + pad, q_y, half, 22.0);
        groove_field = Rect::new(rect.x + pad + half + 6.0, q_y, half, 22.0);
        y += 18.0 + 36.0 * 2.0 + 46.0;
    } else {
        // Track tab header metrics row
        y += 18.0 + 36.0 + 12.0;
    }

    // Track I/O
    let io_y = y + 18.0 + 14.0;
    let io_in = Rect::new(rect.x + pad, io_y, half, 22.0);
    let io_out = Rect::new(rect.x + pad + half + 6.0, io_y, half, 22.0);
    y += 18.0 + 48.0;

    let mut device_rows = Vec::new();
    y += 18.0; // Devices header
    for d in &vm.devices {
        let row = Rect::new(rect.x + pad, y, inner_w, 26.0);
        device_rows.push((d.id, row));
        y += 28.0;
    }
    let add_device = Rect::new(rect.x + pad, y + 2.0, inner_w, 24.0);
    y = add_device.bottom() + 12.0;

    let mut send_knobs = Vec::new();
    y += 18.0; // Sends header
    for s in &vm.sends {
        let row = Rect::new(rect.x + pad, y, inner_w, 26.0);
        let knob_r = Rect::new(row.right() - 88.0, row.y + 2.0, 22.0, 22.0);
        send_knobs.push((s.id, knob_r));
        y += 28.0;
    }
    let add_send = Rect::new(rect.x + pad, y + 2.0, inner_w, 24.0);
    let auto_fy = add_send.bottom() + 12.0 + 18.0 + 14.0;
    let auto_target = Rect::new(rect.x + pad, auto_fy, half, 22.0);
    let auto_mode = Rect::new(rect.x + pad + half + 6.0, auto_fy, half, 22.0);

    InspectorHits {
        tab_rects,
        swatch_rect,
        device_rows,
        send_knobs,
        add_device,
        add_send,
        clip_loop,
        clip_gain,
        clip_transpose,
        quantize_chip,
        groove_field,
        io_in,
        io_out,
        auto_target,
        auto_mode,
    }
}

pub fn register_inspector_hits(layout: &InspectorHits, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(
            ID_TAB_INSPECTOR,
            layout.tab_rects[0],
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_TAB_TRACK,
            layout.tab_rects[1],
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_CLIP_SWATCH,
            layout.swatch_rect,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
    for &(id, r) in &layout.device_rows {
        hits.add(
            HitRegion::new(ID_DEVICE_ROW_BASE.child(id), r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.add(
        HitRegion::new(
            ID_ADD_DEVICE,
            layout.add_device,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
    for &(id, r) in &layout.send_knobs {
        hits.add(
            HitRegion::new(
                ID_SEND_KNOB_BASE.child(id),
                r,
                Sense::CLICK | Sense::DRAG | Sense::FOCUS,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs)
            .slop(SMALL_TARGET_SLOP),
        );
    }
    hits.add(
        HitRegion::new(ID_ADD_SEND, layout.add_send, Sense::CLICK | Sense::FOCUS)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
    for (id, r, sense, cur) in [
        (ID_INSP_CLIP_LOOP, layout.clip_loop, Sense::CLICK, CursorIcon::Pointer),
        (
            ID_INSP_CLIP_GAIN,
            layout.clip_gain,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
        (
            ID_INSP_CLIP_TRANSPOSE,
            layout.clip_transpose,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
        (ID_INSP_QUANTIZE, layout.quantize_chip, Sense::CLICK, CursorIcon::Pointer),
        (
            ID_INSP_GROOVE,
            layout.groove_field,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
        (ID_INSP_IO_IN, layout.io_in, Sense::CLICK, CursorIcon::Pointer),
        (ID_INSP_IO_OUT, layout.io_out, Sense::CLICK, CursorIcon::Pointer),
        (ID_INSP_AUTO_TARGET, layout.auto_target, Sense::CLICK, CursorIcon::Pointer),
        (ID_INSP_AUTO_MODE, layout.auto_mode, Sense::CLICK, CursorIcon::Pointer),
    ] {
        if r.width > 1.0 && r.height > 1.0 {
            hits.add(
                HitRegion::new(id, r, sense)
                    .layer(ZLayer::Base)
                    .cursor(cur)
                    .auto_slop(),
            );
        }
    }
}

pub fn paint_inspector(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &InspectorHits,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    draw_sheet(rect, radius::SHEET, None, pal, ctx.craft, ctx.cmds);
    if ws.layout_edit_mode {
        draw_layout_edit_outline(rect.inflate(-3.0), radius::SHEET - 2.0, pal, ctx.cmds);
    }
    ctx.cmds.push(Command::PushRoundedClip {
        rect,
        radius: radius::SHEET,
    });

    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);

    // Tabs: 检查器 | 轨道
    let tab_bar = Rect::new(rect.x + pad, rect.y + 8.0, 124.0, 24.0);
    let active_tab = usize::from(ws.left_tab == LeftTab::Track);
    let hovered = [ID_TAB_INSPECTOR, ID_TAB_TRACK]
        .iter()
        .position(|&id| input.hovered() == Some(id));
    let pressed = [ID_TAB_INSPECTOR, ID_TAB_TRACK]
        .iter()
        .position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        tab_bar,
        &[SegmentItem::text("检查器"), SegmentItem::text("轨道")],
        active_tab,
        hovered,
        pressed,
        false,
    );

    // Selected clip header card
    let card_r = Rect::new(rect.x + pad, tab_bar.bottom() + 10.0, inner_w, 50.0);
    let track_color = vm.track_color(vm.selected_track_id, ctx.theme);
    ctx.cmds.push(Command::RoundedRect {
        rect: card_r,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    // Left track colour bar
    ctx.cmds.push(Command::Rect {
        rect: Rect::new(card_r.x + 8.0, card_r.y + 10.0, 2.5, card_r.height - 20.0),
        radius: 1.25,
        color: track_color,
    });
    let tr = vm.selected_track();
    let tr_name = tr.map_or("未选择轨道", |t| t.name.as_str());
    let (clip_title, clip_sub): (String, String) = if vm.view_mode == ViewMode::Comp {
        let title = vm
            .selected_clip()
            .map(|c| c.title.clone())
            .or_else(|| tr.map(|t| t.name.clone()))
            .unwrap_or_else(|| "未选择片段".to_owned());
        (
            title,
            format!("音频 · {} · {} 条", tr_name, vm.comp_takes.len()),
        )
    } else if let Some(c) = vm.selected_clip() {
        let sub = match c.kind {
            ClipKindVm::Midi => format!("MIDI 片段 · {} · {} 个音符", tr_name, vm.midi_notes.len()),
            ClipKindVm::Audio => format!("音频片段 · {}", tr_name),
        };
        (c.title.clone(), sub)
    } else if let Some(t) = tr {
        (t.name.clone(), "未选择片段".to_owned())
    } else {
        ("未选择片段".to_owned(), "—".to_owned())
    };
    let serif = type_scale::DISPLAY_SERIF_13.with_size(15.5);
    ctx.text.draw_label(
        &clip_title,
        &serif,
        Rect::new(card_r.x + 16.0, card_r.y + 6.0, card_r.width - 56.0, 20.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &clip_sub,
        &type_scale::CAPTION_10,
        Rect::new(card_r.x + 16.0, card_r.y + 27.0, card_r.width - 56.0, 15.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    draw_color_swatch(
        layout.swatch_rect,
        track_color,
        vm.color_picker_open,
        input.hovered() == Some(ID_CLIP_SWATCH),
        pal,
        ctx.cmds,
    );

    let mut y = card_r.bottom() + 10.0;

    if ws.left_tab == LeftTab::Inspector {
        // In Edit mode: Note MPE parameter grid
        if vm.view_mode == ViewMode::Edit {
            let sel_notes: Vec<_> = vm.midi_notes.iter().filter(|n| n.selected).collect();
            let sel_hdr = if sel_notes.is_empty() {
                "未选音符".to_owned()
            } else {
                format!("已选 {}", sel_notes.len())
            };
            let vel_str = if sel_notes.is_empty() {
                "—".to_owned()
            } else {
                let vmin = sel_notes.iter().map(|n| n.velocity).min().unwrap_or(0);
                let vmax = sel_notes.iter().map(|n| n.velocity).max().unwrap_or(0);
                if vmin == vmax {
                    format!("{vmin}")
                } else {
                    format!("{vmin}–{vmax}")
                }
            };
            let (rel_str, chance_str, pitch_str, press_str, slide_str) = if sel_notes.is_empty() {
                (
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                )
            } else {
                let rel_avg = (sel_notes
                    .iter()
                    .map(|n| f32::from(n.release_velocity))
                    .sum::<f32>()
                    / sel_notes.len() as f32)
                    .round() as u8;
                let chance_avg = (sel_notes.iter().map(|n| n.chance * 100.0).sum::<f32>()
                    / sel_notes.len() as f32)
                    .round() as i32;
                let press_avg = (sel_notes.iter().map(|n| n.pressure).sum::<f32>()
                    / sel_notes.len() as f32
                    * 100.0)
                    .round() as i32;
                let pitch_avg = sel_notes
                    .iter()
                    .map(|n| n.pitch_bend_cents / 100.0)
                    .sum::<f32>()
                    / sel_notes.len() as f32;
                let transpose = vm.selected_clip().map_or(0, |c| c.transpose) as f32 + pitch_avg;
                let mpe_avg = sel_notes
                    .iter()
                    .filter_map(|n| n.mpe_curve.last().map(|&(_, v)| v))
                    .collect::<Vec<_>>();
                let slide = if mpe_avg.is_empty() {
                    let avg = (sel_notes.iter().map(|n| n.timbre).sum::<f32>()
                        / sel_notes.len() as f32)
                        .clamp(0.0, 1.0);
                    format!("{:.0}%", avg * 100.0)
                } else {
                    let avg = (mpe_avg.iter().sum::<f32>() / mpe_avg.len() as f32).clamp(0.0, 1.0);
                    format!("{:.0}%", avg * 100.0)
                };
                (
                    format!("{rel_avg}"),
                    format!("{chance_avg}%"),
                    format!("{:+.1} 半音", transpose),
                    format!("{press_avg}%"),
                    slide,
                )
            };
            draw_section_header(ctx, rect.x + pad, y, inner_w, "音符", Some(&sel_hdr));
            y += 18.0;
            draw_3col_fields(
                ctx,
                rect.x + pad,
                y,
                inner_w,
                [
                    ("Velocity", vel_str.as_str()),
                    ("Release", rel_str.as_str()),
                    ("Chance", chance_str.as_str()),
                ],
            );
            y += 36.0;
            draw_3col_fields(
                ctx,
                rect.x + pad,
                y,
                inner_w,
                [
                    ("Pitch", pitch_str.as_str()),
                    ("Pressure", press_str.as_str()),
                    ("Slide", slide_str.as_str()),
                ],
            );
            y += 46.0;
        }

        // Clip parameter grid (`片段` / `音频片段`)
        let clip_hdr = if vm.view_mode == ViewMode::Comp
            || vm
                .selected_clip()
                .is_some_and(|c| c.kind == ClipKindVm::Audio)
        {
            "音频片段"
        } else {
            "片段"
        };
        draw_section_header(ctx, rect.x + pad, y, inner_w, clip_hdr, None);
        y += 18.0;
        let meter = vm.meter_num.max(1);
        let beat_ticks = vm.beat_ticks();
        let (start_str, len_str, off_str, loop_str, gain_str, trans_str) =
            if let Some(c) = vm.selected_clip() {
                let loop_whole = c.loop_bars.floor() as u32;
                let loop_beats = ((c.loop_bars.fract() * f32::from(meter)).round() as u32) % u32::from(meter);
                let loop_dot = if c.loop_enabled { "•" } else { "○" };
                (
                    format_ticks_pos(c.start_tick, meter, beat_ticks),
                    format_ticks_dur(c.length_ticks, meter, beat_ticks),
                    "0.0.0".to_owned(),
                    format!("{loop_dot} {loop_whole}.{loop_beats}.0"),
                    format!("{:.1} dB", c.gain_db),
                    format!("{} 半音", c.transpose),
                )
            } else {
                (
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                    "—".to_owned(),
                )
            };
        draw_3col_fields(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("起点", start_str.as_str()),
                ("长度", len_str.as_str()),
                ("偏移", off_str.as_str()),
            ],
        );
        y += 36.0;
        draw_3col_fields_with_ids(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("循环", loop_str.as_str(), Some(ID_INSP_CLIP_LOOP)),
                ("增益", gain_str.as_str(), Some(ID_INSP_CLIP_GAIN)),
                ("移调", trans_str.as_str(), Some(ID_INSP_CLIP_TRANSPOSE)),
            ],
            input,
        );
        y += 36.0;

        // Quantize & Swing (or Elastic & Pitch in Comp)
        let half = (inner_w - 6.0) * 0.5;
        let (l1, v1, l2, v2): (&str, String, &str, String) = if vm.view_mode == ViewMode::Comp {
            let elastic = if vm.selected_clip().is_some() {
                "Elastic · Mono".to_owned()
            } else {
                "—".to_owned()
            };
            let pitch_ct = vm.selected_clip().map_or(0, |c| c.transpose * 100);
            ("伸缩", elastic, "Pitch", format!("{pitch_ct} ct"))
        } else {
            (
                "量化",
                vm.snap_label.clone(),
                "摇摆",
                format!("{}%", vm.groove_pct),
            )
        };
        ctx.text.draw_label(
            l1,
            &type_scale::CAPTION_10,
            Rect::new(rect.x + pad, y, half, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_select_chip(
            ctx,
            Rect::new(rect.x + pad, y + 14.0, half, 22.0),
            &v1,
            WidgetState::from_input(ID_INSP_QUANTIZE, input),
        );
        ctx.text.draw_label(
            l2,
            &type_scale::CAPTION_10,
            Rect::new(rect.x + pad + half + 6.0, y, half, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_scrub_field(
            ctx,
            Rect::new(rect.x + pad + half + 6.0, y + 14.0, half, 22.0),
            &v2,
            None,
            TextAlign::Start,
            WidgetState::from_input(ID_INSP_GROOVE, input),
        );
        y += 46.0;
    } else {
        // LeftTab::Track — Track overview controls
        let tr_title = tr.map_or("未选择轨道", |t| t.name.as_str());
        let tr_state = tr.map_or_else(
            || "—".to_owned(),
            |t| {
                format!(
                    "{}{}{}",
                    if t.mute { "M " } else { "" },
                    if t.solo { "S " } else { "" },
                    if t.arm { "Arm" } else { "空闲" }
                )
            },
        );
        draw_section_header(ctx, rect.x + pad, y, inner_w, tr_title, Some(&tr_state));
        y += 18.0;
        let db_str = tr.map_or("—".to_owned(), |t| format!("{:+.1} dB", t.gain_db));
        let pan_str = tr.map_or("—".to_owned(), |t| {
            if t.pan.abs() < 0.02 {
                "C".to_owned()
            } else if t.pan < 0.0 {
                format!("L{:.0}", t.pan.abs() * 50.0)
            } else {
                format!("R{:.0}", t.pan * 50.0)
            }
        });
        let kind_str = match tr.map(|t| t.kind) {
            Some(TrackKindVm::Midi) => "MIDI",
            Some(TrackKindVm::Audio) => "Audio",
            Some(TrackKindVm::Group) => "Group",
            Some(TrackKindVm::Return) => "Return",
            Some(TrackKindVm::Master) => "Master",
            None => "—",
        };
        draw_3col_fields(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("音量", db_str.as_str()),
                ("声像", pan_str.as_str()),
                ("类型", kind_str),
            ],
        );
        y += 48.0;
    }

    // Track I/O
    let half = (inner_w - 6.0) * 0.5;
    let tr_hdr = tr.map_or_else(
        || "轨道 · 未选择".to_owned(),
        |t| format!("轨道 · {}", t.name),
    );
    draw_section_header(ctx, rect.x + pad, y, inner_w, &tr_hdr, None);
    y += 18.0;
    let in_lbl = tr
        .map(|t| t.input_label.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match tr.map(|t| t.kind) {
            Some(TrackKindVm::Midi) => "全部 MIDI · 通道 1",
            Some(TrackKindVm::Audio) => "立体声输入 1–2",
            Some(TrackKindVm::Group) => "编组总线",
            Some(TrackKindVm::Return) => "效果返回",
            Some(TrackKindVm::Master) => "内部总线",
            None => "—",
        });
    let out_lbl = tr.map_or("—", |t| t.routing_label.as_str());
    ctx.text.draw_label(
        "输入",
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, y, half, 13.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    draw_select_chip(
        ctx,
        Rect::new(rect.x + pad, y + 14.0, half, 22.0),
        in_lbl,
        WidgetState::from_input(ID_INSP_IO_IN, input),
    );
    ctx.text.draw_label(
        "输出",
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad + half + 6.0, y, half, 13.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    draw_select_chip(
        ctx,
        Rect::new(rect.x + pad + half + 6.0, y + 14.0, half, 22.0),
        out_lbl,
        WidgetState::from_input(ID_INSP_IO_OUT, input),
    );
    y += 48.0;

    let _ = draw_pill_button; // keep import cleanly used if needed

    sections::paint_lower_sections(
        ctx,
        rect,
        pad,
        inner_w,
        half,
        y,
        track_color,
        layout,
        vm,
        input,
    );

    ctx.cmds.push(Command::PopClip);
}

fn draw_3col_fields_with_ids(
    ctx: &mut PaintCtx<'_>,
    x: f32,
    y: f32,
    w: f32,
    cols: [(&str, &str, Option<WidgetId>); 3],
    input: &InputState,
) {
    let gap = 5.0;
    let cw = (w - gap * 2.0) / 3.0;
    let pal = ctx.palette;
    for (i, &(label, val, wid)) in cols.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(cx, y, cw, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        let st = wid.map_or(WidgetState::NORMAL, |id| WidgetState::from_input(id, input));
        draw_scrub_field(
            ctx,
            Rect::new(cx, y + 14.0, cw, 20.0),
            val,
            None,
            TextAlign::Start,
            st,
        );
    }
}

pub(crate) fn draw_section_header(
    ctx: &mut PaintCtx<'_>,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    right: Option<&str>,
) {
    let pal = ctx.palette;
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_12,
        Rect::new(x, y, w * 0.65, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    if let Some(r) = right {
        ctx.text.draw_label(
            r,
            &type_scale::CAPTION_10,
            Rect::new(x + w * 0.5, y, w * 0.5, 16.0),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }
}

fn draw_3col_fields(ctx: &mut PaintCtx<'_>, x: f32, y: f32, w: f32, cols: [(&str, &str); 3]) {
    let gap = 5.0;
    let cw = (w - gap * 2.0) / 3.0;
    let pal = ctx.palette;
    for (i, &(label, val)) in cols.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(cx, y, cw, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_scrub_field(
            ctx,
            Rect::new(cx, y + 14.0, cw, 20.0),
            val,
            None,
            TextAlign::Start,
            WidgetState::NORMAL,
        );
    }
}

fn format_ticks_pos(ticks: f64, meter_num: u8, beat_ticks: f64) -> String {
    let beats = (ticks / beat_ticks.max(1.0)).max(0.0);
    let m = f64::from(meter_num.max(1));
    let bar = (beats / m).floor() as u32 + 1;
    let rem = beats % m;
    let beat = rem.floor() as u32 + 1;
    let sub = ((rem.fract() * 4.0).floor() as u32) + 1;
    format!("{bar}.{beat}.{sub}")
}

fn format_ticks_dur(ticks: f64, meter_num: u8, beat_ticks: f64) -> String {
    let beats = (ticks / beat_ticks.max(1.0)).max(0.0);
    let m = f64::from(meter_num.max(1));
    let bars = (beats / m).floor() as u32;
    let rem = beats % m;
    let beat = rem.floor() as u32;
    let sub = (rem.fract() * 4.0).floor() as u32;
    format!("{bars}.{beat}.{sub}")
}
