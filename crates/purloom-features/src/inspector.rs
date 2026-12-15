//! Left 240px Context Inspector Sheet (`检查器 | 轨道`): selected clip/note/track card + colour swatch,
//! Edit-mode MPE note parameters, Hybrid `AudioOrInstrument` badge & dual MIDI/Audio routing,
//! multi-selection mixed-state striping & statistical Histograms, devices, sends, automation.

#[path = "inspector_panels.rs"]
mod panels;
#[path = "inspector_sections.rs"]
mod sections;
pub(crate) use panels::{handle_panel_click, panel_hint};

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, LeftTab, Sense, TextAlign,
    WidgetId, Workspace, ZLayer, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_color_swatch, draw_layout_edit_outline, draw_segmented_control, draw_select_chip,
    draw_sheet, PaintCtx, SegmentItem, WidgetState,
};

use crate::snapshot::{
    split_hybrid_input_labels, ClipKindVm, HistogramSummaryVm, HistogramTargetKind,
    MultiSelectSummaryVm, StudioViewModel, TrackKindVm, ViewMode,
};
use sections::{
    draw_badge_pill, draw_mixed_scrub_field, draw_mixed_select_chip, layout_histogram_block,
    paint_histogram_section,
};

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
pub const ID_INSP_IO_MIDI_IN: WidgetId = WidgetId::named("inspector.track.io_midi_in");
pub const ID_INSP_IO_AUDIO_IN: WidgetId = WidgetId::named("inspector.track.io_audio_in");
pub const ID_INSP_IO_OUT: WidgetId = WidgetId::named("inspector.track.io_out");
pub const ID_INSP_AUTO_TARGET: WidgetId = WidgetId::named("inspector.track.auto_target");
pub const ID_INSP_AUTO_MODE: WidgetId = WidgetId::named("inspector.track.auto_mode");
pub const ID_INSP_HIST_TARGET_BASE: WidgetId = WidgetId::named("inspector.hist.target");
pub const ID_INSP_HIST_CANVAS: WidgetId = WidgetId::named("inspector.hist.canvas");
pub const ID_INSP_HIST_OFFSET: WidgetId = WidgetId::named("inspector.hist.offset");
pub const ID_INSP_HIST_SPREAD: WidgetId = WidgetId::named("inspector.hist.spread");
pub const ID_INSP_HIST_HUMANIZE: WidgetId = WidgetId::named("inspector.hist.humanize");

const NOTE_HIST_TARGETS: &[HistogramTargetKind] = &[
    HistogramTargetKind::NoteVelocity,
    HistogramTargetKind::NotePitch,
    HistogramTargetKind::NoteTimingOffset,
    HistogramTargetKind::NoteDuration,
];

const CLIP_HIST_TARGETS: &[HistogramTargetKind] = &[
    HistogramTargetKind::ClipGain,
    HistogramTargetKind::ClipTranspose,
    HistogramTargetKind::ClipPan,
    HistogramTargetKind::ClipFades,
];

const TRACK_HIST_TARGETS: &[HistogramTargetKind] = &[
    HistogramTargetKind::TrackGain,
    HistogramTargetKind::TrackPan,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistContext {
    None,
    Notes,
    Clips,
    Tracks,
}

fn resolve_summary(vm: &StudioViewModel) -> MultiSelectSummaryVm {
    let eff_notes = vm.effective_selected_note_ids().len();
    let eff_clips = vm.clip_selection().len();
    let eff_tracks = vm.track_selection().len();
    if vm.multi_select.notes.count == eff_notes
        && vm.multi_select.clips.count == eff_clips
        && vm.multi_select.tracks.count == eff_tracks
        && (eff_notes > 0 || eff_clips > 0 || eff_tracks > 0)
    {
        vm.multi_select.clone()
    } else {
        vm.compute_multi_select_summary()
    }
}

fn inspector_clip(vm: &StudioViewModel) -> Option<&crate::snapshot::ClipVm> {
    if vm.view_mode == ViewMode::Comp {
        vm.comp_reference_clip()
    } else {
        vm.selected_clip()
    }
}

fn active_hist_context(
    vm: &StudioViewModel,
    ws: &Workspace,
    summary: &MultiSelectSummaryVm,
) -> HistContext {
    if ws.left_tab == LeftTab::Track {
        if summary.tracks.count > 1 {
            HistContext::Tracks
        } else {
            HistContext::None
        }
    } else if vm.view_mode == ViewMode::Edit && summary.notes.count > 1 {
        HistContext::Notes
    } else if summary.clips.count > 1 {
        HistContext::Clips
    } else if summary.tracks.count > 1 {
        HistContext::Tracks
    } else {
        HistContext::None
    }
}

fn targets_for_context(ctx: HistContext) -> &'static [HistogramTargetKind] {
    match ctx {
        HistContext::None => &[],
        HistContext::Notes => NOTE_HIST_TARGETS,
        HistContext::Clips => CLIP_HIST_TARGETS,
        HistContext::Tracks => TRACK_HIST_TARGETS,
    }
}

fn resolve_hist_target(
    requested: HistogramTargetKind,
    targets: &[HistogramTargetKind],
) -> HistogramTargetKind {
    if targets.contains(&requested) {
        requested
    } else {
        targets.first().copied().unwrap_or(requested)
    }
}

fn select_histogram(
    summary: &MultiSelectSummaryVm,
    target: HistogramTargetKind,
) -> &HistogramSummaryVm {
    match target {
        HistogramTargetKind::NoteVelocity => &summary.notes.velocity,
        HistogramTargetKind::NotePitch => &summary.notes.pitch,
        HistogramTargetKind::NoteTimingOffset => &summary.notes.timing_offset,
        HistogramTargetKind::NoteDuration => &summary.notes.duration,
        HistogramTargetKind::ClipGain => &summary.clips.gain_db,
        HistogramTargetKind::ClipTranspose => &summary.clips.transpose,
        HistogramTargetKind::ClipPan => &summary.clips.pan,
        HistogramTargetKind::ClipFades => &summary.clips.fade_in_beats,
        HistogramTargetKind::TrackGain => &summary.tracks.gain_db,
        HistogramTargetKind::TrackPan => &summary.tracks.pan,
    }
}

#[derive(Clone, Debug, Default)]
pub struct InspectorHits {
    panels: panels::Panels,
    pub rect: Rect,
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
    pub io_midi_in: Rect,
    pub io_audio_in: Rect,
    pub io_out: Rect,
    pub auto_target: Rect,
    pub auto_mode: Rect,
    pub hist_targets: Vec<(HistogramTargetKind, Rect)>,
    pub hist_canvas: Rect,
    pub hist_offset: Rect,
    pub hist_spread: Rect,
    pub hist_humanize: Rect,
}

pub fn layout_inspector(rect: Rect, vm: &StudioViewModel) -> InspectorHits {
    layout_inspector_for(rect, vm, &Workspace::default())
}

pub(crate) fn layout_inspector_for(
    rect: Rect,
    vm: &StudioViewModel,
    ws: &Workspace,
) -> InspectorHits {
    let summary = resolve_summary(vm);
    let hist_ctx = active_hist_context(vm, ws, &summary);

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

    let is_hybrid = summary.tracks.count <= 1
        && vm
            .selected_track()
            .is_some_and(|t| t.kind == TrackKindVm::AudioOrInstrument);
    let show_quantize = vm.view_mode != ViewMode::Comp;
    let clip_height = 18.0 + 36.0 * 2.0 + if show_quantize { 46.0 } else { 10.0 };
    let upper_content =
        64.0 + if ws.left_tab == LeftTab::Track {
            66.0
        } else {
            clip_height
                + if vm.view_mode == ViewMode::Edit {
                    100.0
                } else {
                    0.0
                }
        } + if matches!(hist_ctx, HistContext::Notes | HistContext::Tracks) {
            sections::HISTOGRAM_SECTION_HEIGHT
        } else {
            0.0
        };
    let panels = panels::Panels::new(rect, vm, ws, is_hybrid, upper_content);
    let card_y = tab_bar.bottom() + 10.0 - panels.offset[0];
    let card_r = Rect::new(rect.x + pad, card_y, inner_w, 50.0);
    let swatch_rect = Rect::new(card_r.right() - 32.0, card_r.center().y - 11.0, 22.0, 22.0);

    let mut y = card_r.bottom() + 10.0;
    let mut clip_loop = Rect::ZERO;
    let mut clip_gain = Rect::ZERO;
    let mut clip_transpose = Rect::ZERO;
    let mut quantize_chip = Rect::ZERO;
    let mut groove_field = Rect::ZERO;

    let mut hist_targets = Vec::new();
    let mut hist_canvas = Rect::ZERO;
    let mut hist_offset = Rect::ZERO;
    let mut hist_spread = Rect::ZERO;
    let mut hist_humanize = Rect::ZERO;

    if ws.left_tab == LeftTab::Inspector {
        if vm.view_mode == ViewMode::Edit {
            y += 18.0 + 36.0 * 2.0 + 10.0; // Note section
            if hist_ctx == HistContext::Notes {
                let hb =
                    layout_histogram_block(rect.x + pad, y, inner_w, targets_for_context(hist_ctx));
                hist_targets = hb.targets;
                hist_canvas = hb.canvas;
                hist_offset = hb.offset;
                hist_spread = hb.spread;
                hist_humanize = hb.humanize;
                y = hb.next_y;
            }
        }
        // Clip section
        if let Some(clip) = inspector_clip(vm) {
            let row2_y = y + 18.0 + 36.0 + 14.0;
            if clip.kind == ClipKindVm::Audio {
                clip_loop = Rect::new(rect.x + pad, row2_y, cw3, 20.0);
                clip_gain = Rect::new(rect.x + pad + (cw3 + gap3), row2_y, cw3, 20.0);
            }
            clip_transpose = Rect::new(rect.x + pad + (cw3 + gap3) * 2.0, row2_y, cw3, 20.0);
        }
        if show_quantize {
            let q_y = y + 18.0 + 36.0 * 2.0 + 14.0;
            quantize_chip = Rect::new(rect.x + pad, q_y, half, 22.0);
            groove_field = Rect::new(rect.x + pad + half + 6.0, q_y, half, 22.0);
        }
        y += clip_height;
    } else {
        // Track tab header metrics row
        y += 18.0 + 36.0 + 12.0;
    }

    if hist_ctx == HistContext::Tracks {
        let hb = layout_histogram_block(rect.x + pad, y, inner_w, targets_for_context(hist_ctx));
        hist_targets = hb.targets;
        hist_canvas = hb.canvas;
        hist_offset = hb.offset;
        hist_spread = hb.spread;
        hist_humanize = hb.humanize;
    }
    let [routing, devices, sends, automation] = ws.inspector_sections;
    let [io_top, device_top, send_top, auto_top] = panels.section_y;
    let io_y = io_top + 32.0;
    let (io_in, io_midi_in, io_audio_in, io_out) = if !routing {
        (Rect::ZERO, Rect::ZERO, Rect::ZERO, Rect::ZERO)
    } else if is_hybrid {
        let midi_in = Rect::new(rect.x + pad, io_y, half, 22.0);
        let audio_in = Rect::new(rect.x + pad + half + 6.0, io_y, half, 22.0);
        let out_y = io_y + 40.0;
        let out = Rect::new(rect.x + pad, out_y, half, 22.0);
        (midi_in, midi_in, audio_in, out)
    } else {
        let in_r = Rect::new(rect.x + pad, io_y, half, 22.0);
        let out_r = Rect::new(rect.x + pad + half + 6.0, io_y, half, 22.0);
        (in_r, Rect::ZERO, Rect::ZERO, out_r)
    };
    let mut device_rows = Vec::new();
    let mut add_device = Rect::ZERO;
    if devices {
        y = device_top + 18.0;
        for d in &vm.devices {
            device_rows.push((d.id, Rect::new(rect.x + pad, y, inner_w, 26.0)));
            y += 28.0;
        }
        add_device = Rect::new(rect.x + pad, y + 2.0, inner_w, 24.0);
    }
    let mut send_knobs = Vec::new();
    let mut add_send = Rect::ZERO;
    if sends {
        y = send_top + 18.0;
        for send in &vm.sends {
            send_knobs.push((
                send.id,
                Rect::new(rect.right() - pad - 88.0, y + 2.0, 22.0, 22.0),
            ));
            y += 28.0;
        }
        add_send = Rect::new(rect.x + pad, y + 2.0, inner_w, 24.0);
    }
    let (auto_target, auto_mode) = if automation {
        (
            Rect::new(rect.x + pad, auto_top + 32.0, half, 22.0),
            Rect::new(rect.x + pad + half + 6.0, auto_top + 32.0, half, 22.0),
        )
    } else {
        (Rect::ZERO, Rect::ZERO)
    };
    InspectorHits {
        rect,
        panels,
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
        io_midi_in,
        io_audio_in,
        io_out,
        auto_target,
        auto_mode,
        hist_targets,
        hist_canvas,
        hist_offset,
        hist_spread,
        hist_humanize,
    }
}

pub fn register_inspector_hits(layout: &InspectorHits, hits: &mut HitStack) {
    hits.push_clip(layout.rect);
    layout.panels.register(hits);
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
    hits.push_clip(layout.panels.upper);
    hits.add(
        HitRegion::new(
            ID_CLIP_SWATCH,
            layout.swatch_rect,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Base)
        .cursor(CursorIcon::Pointer),
    );
    for (idx, &(_, r)) in layout.hist_targets.iter().enumerate() {
        if r.width > 1.0 && r.height > 1.0 {
            hits.add(
                HitRegion::new(ID_INSP_HIST_TARGET_BASE.child(idx as u64), r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
            );
        }
    }
    for (id, r, sense, cur) in [
        (
            ID_INSP_CLIP_LOOP,
            layout.clip_loop,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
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
        (
            ID_INSP_QUANTIZE,
            layout.quantize_chip,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
        (
            ID_INSP_GROOVE,
            layout.groove_field,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
        (
            ID_INSP_HIST_CANVAS,
            layout.hist_canvas,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeEw,
        ),
        (
            ID_INSP_HIST_OFFSET,
            layout.hist_offset,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
        (
            ID_INSP_HIST_SPREAD,
            layout.hist_spread,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
        (
            ID_INSP_HIST_HUMANIZE,
            layout.hist_humanize,
            Sense::CLICK | Sense::DRAG | Sense::SCROLL,
            CursorIcon::ResizeNs,
        ),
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
    hits.pop_clip();
    hits.push_clip(layout.panels.lower);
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
    let has_hybrid_io = layout.io_midi_in.width > 1.0 && layout.io_audio_in.width > 1.0;
    let io_in_region = if has_hybrid_io {
        Rect::ZERO
    } else {
        layout.io_in
    };
    for (id, r, sense, cur) in [
        (
            ID_INSP_IO_IN,
            io_in_region,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
        (
            ID_INSP_IO_MIDI_IN,
            layout.io_midi_in,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
        (
            ID_INSP_IO_AUDIO_IN,
            layout.io_audio_in,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
        (
            ID_INSP_IO_OUT,
            layout.io_out,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
        (
            ID_INSP_AUTO_TARGET,
            layout.auto_target,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
        (
            ID_INSP_AUTO_MODE,
            layout.auto_mode,
            Sense::CLICK,
            CursorIcon::Pointer,
        ),
    ] {
        hits.add(HitRegion::new(id, r, sense).layer(ZLayer::Base).cursor(cur));
    }
    hits.pop_clip();
    hits.pop_clip();
}

/// Returns the `(title, subtitle)` header pair shown in the Context Inspector card.
pub fn inspector_header_texts(vm: &StudioViewModel) -> (String, String) {
    let summary = resolve_summary(vm);
    let tr = vm.selected_track();
    let tr_name = tr.map_or("未选择轨道", |t| t.name.as_str());
    if summary.tracks.count > 1 {
        (
            "多选轨道".to_owned(),
            format!("{} 条轨道 · 上下文检查器", summary.tracks.count),
        )
    } else if summary.clips.count > 1 {
        (
            "多选片段".to_owned(),
            format!("{} 个片段 · {tr_name}", summary.clips.count),
        )
    } else if vm.view_mode == ViewMode::Comp {
        let title = vm
            .comp_reference_clip()
            .map(|c| c.title.clone())
            .or_else(|| tr.map(|t| t.name.clone()))
            .unwrap_or_else(|| "未选择片段".to_owned());
        (
            title,
            format!("音频 · {} · {} 条", tr_name, vm.comp_takes.len()),
        )
    } else if let Some(c) = vm.selected_clip() {
        let sub = if vm.view_mode == ViewMode::Edit && summary.notes.count > 1 {
            format!("{} 个音符 · {}", summary.notes.count, tr_name)
        } else {
            match c.kind {
                ClipKindVm::Midi => {
                    format!("MIDI 片段 · {} · {} 个音符", tr_name, vm.midi_notes.len())
                }
                ClipKindVm::Audio => format!("音频片段 · {}", tr_name),
            }
        };
        (c.title.clone(), sub)
    } else if let Some(t) = tr {
        let sub = if t.kind == TrackKindVm::AudioOrInstrument {
            "混合轨（MIDI 和音频）".to_owned()
        } else {
            "未选择片段".to_owned()
        };
        (t.name.clone(), sub)
    } else {
        ("未选择片段".to_owned(), "—".to_owned())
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
    let summary = resolve_summary(vm);
    let hist_ctx = active_hist_context(vm, ws, &summary);
    let hist_targets = targets_for_context(hist_ctx);
    let active_hist_target = resolve_hist_target(summary.active_histogram, hist_targets);
    let active_hist = select_histogram(&summary, active_hist_target);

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
        &[SegmentItem::text("选区"), SegmentItem::text("轨道")],
        active_tab,
        hovered,
        pressed,
        false,
    );

    layout.panels.paint(ctx, ws, input);
    ctx.cmds.push(Command::PushClip(layout.panels.upper));
    let upper_start = ctx.cmds.len();
    let card_r = Rect::new(
        rect.x + pad,
        tab_bar.bottom() + 10.0 - layout.panels.offset[0],
        inner_w,
        50.0,
    );
    let track_color = vm.track_color(vm.selected_track_id, ctx.theme);
    let identity = crate::track_identity::TrackIdentity::find(vm, vm.selected_track_id);
    let left = if let Some(mark) =
        identity.filter(|_| summary.tracks.count <= 1 && summary.clips.count <= 1)
    {
        let rect = Rect::new(
            card_r.x + 1.0,
            card_r.y + 4.0,
            crate::track_identity::WIDTH,
            card_r.height - 10.0,
        );
        mark.paint(ctx, rect, true, false);
        rect.right() + crate::track_identity::GAP
    } else {
        card_r.x + 2.0
    };
    ctx.cmds.push(Command::Line {
        from: purloom_gfx::Point::new(card_r.x, card_r.bottom()),
        to: purloom_gfx::Point::new(card_r.right(), card_r.bottom()),
        width: 1.0,
        color: pal.line.with_alpha(0.65),
    });

    let tr = vm.selected_track();
    let is_hybrid =
        summary.tracks.count <= 1 && tr.is_some_and(|t| t.kind == TrackKindVm::AudioOrInstrument);
    let multi_badge = if summary.tracks.count > 1 {
        Some(format!("{} 条轨道", summary.tracks.count))
    } else if summary.clips.count > 1 {
        Some(format!("{} 个片段", summary.clips.count))
    } else if vm.view_mode == ViewMode::Edit && summary.notes.count > 1 {
        Some(format!("{} 个音符", summary.notes.count))
    } else {
        None
    };

    let (clip_title, clip_sub) = if ws.left_tab == LeftTab::Track && summary.tracks.count <= 1 {
        tr.map_or_else(
            || ("未选择轨道".to_owned(), String::new()),
            |t| (t.name.clone(), format!("输出 · {}", t.routing_label)),
        )
    } else {
        inspector_header_texts(vm)
    };

    let right = layout.swatch_rect.x
        - if is_hybrid || multi_badge.is_some() {
            60.0
        } else {
            6.0
        };
    let title_style = type_scale::LABEL_13.with_weight(600).with_size(13.5);
    ctx.text.draw_label(
        &clip_title,
        &title_style,
        Rect::new(left, card_r.y + 5.0, (right - left).max(0.0), 20.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &clip_sub,
        &type_scale::CAPTION_10,
        Rect::new(
            left,
            card_r.y + 26.0,
            (layout.swatch_rect.x - 6.0 - left).max(0.0),
            15.0,
        ),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    if let Some(badge) = multi_badge.as_deref() {
        let br = Rect::new(layout.swatch_rect.x - 54.0, card_r.y + 8.0, 48.0, 16.0);
        draw_badge_pill(ctx, br, badge, pal.sub);
    } else if is_hybrid {
        let br = Rect::new(layout.swatch_rect.x - 52.0, card_r.y + 8.0, 46.0, 16.0);
        draw_badge_pill(ctx, br, "混合轨", pal.sub);
    }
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
            let note_count = summary.notes.count;
            let sel_hdr = if note_count == 0 {
                "未选音符".to_owned()
            } else if note_count == 1 {
                let pitch = crate::piano_roll::pitch_label(summary.notes.pitch.mean.round() as i32)
                    .unwrap_or_default();
                format!("{pitch} · 已选 1")
            } else {
                format!("{note_count} 个音符")
            };
            let (vel_str, vel_mix) = if note_count == 0 {
                ("—".to_owned(), false)
            } else if summary.notes.velocity.is_mixed {
                ("混合".to_owned(), true)
            } else {
                (format!("{:.0}", summary.notes.velocity.mean.round()), false)
            };
            let (rel_str, rel_mix) = if note_count == 0 {
                ("—".to_owned(), false)
            } else if summary.notes.release_velocity.is_mixed {
                ("混合".to_owned(), true)
            } else {
                (
                    format!("{:.0}", summary.notes.release_velocity.mean.round()),
                    false,
                )
            };
            let (chance_str, chance_mix) = if note_count == 0 {
                ("—".to_owned(), false)
            } else if summary.notes.chance.is_mixed {
                ("混合".to_owned(), true)
            } else {
                (format!("{:.0}%", summary.notes.chance.mean.round()), false)
            };
            let (pitch_str, pitch_mix) = if note_count == 0 {
                ("—".to_owned(), false)
            } else if summary.notes.pitch_bend_cents.is_mixed {
                ("混合".to_owned(), true)
            } else {
                (
                    format!("{:+.1}", summary.notes.pitch_bend_cents.mean / 100.0),
                    false,
                )
            };
            let (press_str, press_mix) = if note_count == 0 {
                ("—".to_owned(), false)
            } else if summary.notes.pressure.is_mixed {
                ("混合".to_owned(), true)
            } else {
                (
                    format!("{:.0}%", summary.notes.pressure.mean.round()),
                    false,
                )
            };
            let (slide_str, slide_mix) = if note_count == 0 {
                ("—".to_owned(), false)
            } else if summary.notes.timbre.is_mixed {
                ("混合".to_owned(), true)
            } else {
                (format!("{:.0}%", summary.notes.timbre.mean.round()), false)
            };

            draw_section_header(ctx, rect.x + pad, y, inner_w, "音符", Some(&sel_hdr));
            y += 18.0;
            draw_3col_mixed_fields(
                ctx,
                rect.x + pad,
                y,
                inner_w,
                [
                    ("力度", vel_str.as_str(), vel_mix),
                    ("释放力度", rel_str.as_str(), rel_mix),
                    ("概率", chance_str.as_str(), chance_mix),
                ],
            );
            y += 36.0;
            draw_3col_mixed_fields(
                ctx,
                rect.x + pad,
                y,
                inner_w,
                [
                    ("弯音 st", pitch_str.as_str(), pitch_mix),
                    ("压力", press_str.as_str(), press_mix),
                    ("音色", slide_str.as_str(), slide_mix),
                ],
            );
            y += 46.0;

            if hist_ctx == HistContext::Notes {
                let hist_title = format!("分布 · {note_count} 个音符");
                paint_histogram_section(
                    ctx,
                    rect.x + pad,
                    y,
                    inner_w,
                    &hist_title,
                    active_hist_target,
                    active_hist,
                    summary.hist_offset_delta,
                    summary.hist_spread_pct,
                    summary.hist_humanize_pct,
                    track_color,
                    layout,
                    input,
                );
                y += sections::HISTOGRAM_SECTION_HEIGHT;
            }
        }

        // Clip parameter grid (`片段` / `音频片段`)
        let inspected_clip = inspector_clip(vm);
        let clip_count = summary.clips.count;
        let clip_hdr = if clip_count > 1 && summary.clips.kind_mixed {
            "片段 · 混合"
        } else if vm.view_mode == ViewMode::Comp
            || inspected_clip.is_some_and(|c| c.kind == ClipKindVm::Audio)
        {
            "音频片段"
        } else {
            "片段"
        };
        let clip_right = (clip_count > 1).then(|| format!("{clip_count} 个片段"));
        draw_section_header(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            clip_hdr,
            clip_right.as_deref(),
        );
        y += 18.0;

        let meter = vm.meter_num.max(1);
        let beat_ticks = vm.beat_ticks();
        let multi_clip = clip_count > 1;
        let (
            start_str,
            start_mix,
            len_str,
            len_mix,
            off_str,
            off_mix,
            loop_str,
            loop_mix,
            gain_str,
            gain_mix,
            trans_str,
            trans_mix,
        ) = if let Some(c) = inspected_clip {
            let loop_whole = c.loop_bars.floor() as u32;
            let loop_beats =
                ((c.loop_bars.fract() * f32::from(meter)).round() as u32) % u32::from(meter);
            let loop_dot = if c.loop_enabled { "•" } else { "○" };
            let s_mix = multi_clip && summary.clips.start_mixed;
            let l_mix = multi_clip && summary.clips.length_mixed;
            let o_mix = multi_clip && summary.clips.offset_mixed;
            let lp_mix =
                multi_clip && (summary.clips.loop_enabled_mixed || summary.clips.loop_bars_mixed);
            let g_mix = multi_clip && summary.clips.gain_db.is_mixed;
            let t_mix = multi_clip && summary.clips.transpose.is_mixed;
            (
                clip_position(vm, c.start_tick),
                s_mix,
                clip_duration(vm, c.start_tick, c.length_ticks),
                l_mix,
                format_ticks_dur(c.source_offset_ticks.max(0) as f64, meter, beat_ticks),
                o_mix,
                format!("{loop_dot} {loop_whole}.{loop_beats}.0"),
                lp_mix,
                format!("{:.1} dB", c.gain_db),
                g_mix,
                format!("{} 半音", c.transpose),
                t_mix,
            )
        } else {
            (
                "—".to_owned(),
                false,
                "—".to_owned(),
                false,
                "—".to_owned(),
                false,
                "—".to_owned(),
                false,
                "—".to_owned(),
                false,
                "—".to_owned(),
                false,
            )
        };

        draw_3col_mixed_fields(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("起点", start_str.as_str(), start_mix),
                ("长度", len_str.as_str(), len_mix),
                ("偏移", off_str.as_str(), off_mix),
            ],
        );
        y += 36.0;
        let midi = inspected_clip.is_some_and(|clip| clip.kind == ClipKindVm::Midi);
        draw_3col_fields_with_ids(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                (
                    "循环",
                    if midi { "仅音频" } else { &loop_str },
                    (!layout.clip_loop.is_empty()).then_some(ID_INSP_CLIP_LOOP),
                    !midi && loop_mix,
                ),
                (
                    "增益",
                    if midi { "仅音频" } else { &gain_str },
                    (!layout.clip_gain.is_empty()).then_some(ID_INSP_CLIP_GAIN),
                    !midi && gain_mix,
                ),
                (
                    "移调",
                    trans_str.as_str(),
                    (!layout.clip_transpose.is_empty()).then_some(ID_INSP_CLIP_TRANSPOSE),
                    trans_mix,
                ),
            ],
            input,
        );
        y += 36.0;

        if !layout.quantize_chip.is_empty() {
            for (label, field) in [
                ("量化", layout.quantize_chip),
                ("摇摆", layout.groove_field),
            ] {
                ctx.text.draw_label(
                    label,
                    &type_scale::CAPTION_10,
                    Rect::new(field.x, y, field.width, 13.0),
                    TextAlign::Start,
                    pal.muted,
                    ctx.cmds,
                );
            }
            draw_select_chip(
                ctx,
                layout.quantize_chip,
                &vm.snap_label,
                WidgetState::from_input(ID_INSP_QUANTIZE, input),
            );
            draw_mixed_scrub_field(
                ctx,
                layout.groove_field,
                &format!("{}%", vm.groove_pct),
                false,
                TextAlign::Start,
                WidgetState::from_input(ID_INSP_GROOVE, input),
            );
            y += 36.0;
        }
        y += 10.0;
    } else {
        // LeftTab::Track — Track overview controls
        let multi_track = summary.tracks.count > 1;
        let tr_title = if multi_track {
            format!("{} 条轨道", summary.tracks.count)
        } else {
            tr.map_or("未选择轨道", |t| t.name.as_str()).to_owned()
        };
        let tr_state = if multi_track {
            format!("{} 条轨道", summary.tracks.count)
        } else {
            tr.map_or_else(
                || "—".to_owned(),
                |t| {
                    let prefix = if t.kind == TrackKindVm::AudioOrInstrument {
                        "混合 · "
                    } else {
                        ""
                    };
                    format!(
                        "{prefix}{}{}{}",
                        if t.mute { "M " } else { "" },
                        if t.solo { "S " } else { "" },
                        if t.arm { "待录" } else { "空闲" }
                    )
                },
            )
        };
        draw_section_header(ctx, rect.x + pad, y, inner_w, &tr_title, Some(&tr_state));
        y += 18.0;

        let db_mix = multi_track && summary.tracks.gain_db.is_mixed;
        let pan_mix = multi_track && summary.tracks.pan.is_mixed;
        let kind_mix = multi_track && summary.tracks.kind_mixed;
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
        let kind_str = tr.map_or("—", |t| t.kind.badge_label());
        draw_3col_mixed_fields(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("音量", db_str.as_str(), db_mix),
                ("声像", pan_str.as_str(), pan_mix),
                ("类型", kind_str, kind_mix),
            ],
        );
        y += 48.0;
    }

    if hist_ctx == HistContext::Tracks {
        let hist_title = format!("分布 · {} 条轨道", summary.tracks.count);
        paint_histogram_section(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            &hist_title,
            active_hist_target,
            active_hist,
            summary.hist_offset_delta,
            summary.hist_spread_pct,
            summary.hist_humanize_pct,
            track_color,
            layout,
            input,
        );
    }

    panels::finish_pane(ctx, upper_start, layout.panels.upper);
    if layout.panels.lower.is_empty() {
        ctx.cmds.push(Command::PopClip);
        return;
    }
    ctx.cmds.push(Command::PushClip(layout.panels.lower));
    let lower_start = ctx.cmds.len();
    let half = (inner_w - 6.0) * 0.5;
    if !layout.io_in.is_empty() {
        y = layout.panels.section_y[0];
        // Track I/O

        let multi_track = summary.tracks.count > 1;
        let tr_hdr = if multi_track {
            format!("轨道 · {} 条轨道", summary.tracks.count)
        } else {
            tr.map_or_else(
                || "轨道 · 未选择".to_owned(),
                |t| format!("轨道 · {}", t.name),
            )
        };
        let io_badge = is_hybrid.then_some("混合轨");
        draw_section_header(ctx, rect.x + pad, y, inner_w, &tr_hdr, io_badge);
        y += 18.0;

        let in_lbl = tr
            .map(|t| t.input_label.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tr.map_or("—", |t| t.kind.default_input_label()));
        let out_lbl = tr.map_or("—", |t| t.routing_label.as_str());
        let in_mix = multi_track && summary.tracks.input_mixed;
        let out_mix = multi_track && summary.tracks.output_mixed;

        if is_hybrid {
            let (midi_in, audio_in) = split_hybrid_input_labels(in_lbl);
            ctx.text.draw_label(
                "MIDI 输入",
                &type_scale::CAPTION_10,
                Rect::new(rect.x + pad, y, half, 13.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                layout.io_midi_in,
                &midi_in,
                WidgetState::from_input(ID_INSP_IO_MIDI_IN, input),
            );
            ctx.text.draw_label(
                "音频输入",
                &type_scale::CAPTION_10,
                Rect::new(rect.x + pad + half + 6.0, y, half, 13.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                layout.io_audio_in,
                &audio_in,
                WidgetState::from_input(ID_INSP_IO_AUDIO_IN, input),
            );
            y += 40.0;

            ctx.text.draw_label(
                "输出",
                &type_scale::CAPTION_10,
                Rect::new(rect.x + pad, y, half, 13.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                layout.io_out,
                out_lbl,
                WidgetState::from_input(ID_INSP_IO_OUT, input),
            );
            let sc_lbl = tr
                .map(|t| t.sidechain_label.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("无");
            ctx.text.draw_label(
                "侧链",
                &type_scale::CAPTION_10,
                Rect::new(rect.x + pad + half + 6.0, y, half, 13.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                Rect::new(rect.x + pad + half + 6.0, y + 14.0, half, 22.0),
                sc_lbl,
                WidgetState::NORMAL.disabled(sc_lbl == "无"),
            );
        } else {
            ctx.text.draw_label(
                "输入",
                &type_scale::CAPTION_10,
                Rect::new(rect.x + pad, y, half, 13.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            draw_mixed_select_chip(
                ctx,
                Rect::new(rect.x + pad, y + 14.0, half, 22.0),
                in_lbl,
                in_mix,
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
            draw_mixed_select_chip(
                ctx,
                Rect::new(rect.x + pad + half + 6.0, y + 14.0, half, 22.0),
                out_lbl,
                out_mix,
                WidgetState::from_input(ID_INSP_IO_OUT, input),
            );
        }
    }
    sections::paint_lower_sections(
        ctx,
        rect,
        pad,
        inner_w,
        half,
        track_color,
        layout,
        vm,
        input,
    );

    panels::finish_pane(ctx, lower_start, layout.panels.lower);
    ctx.cmds.push(Command::PopClip);
}

fn draw_3col_fields_with_ids(
    ctx: &mut PaintCtx<'_>,
    x: f32,
    y: f32,
    w: f32,
    cols: [(&str, &str, Option<WidgetId>, bool); 3],
    input: &InputState,
) {
    let gap = 5.0;
    let cw = (w - gap * 2.0) / 3.0;
    let pal = ctx.palette;
    for (i, &(label, val, wid, is_mixed)) in cols.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(cx, y, cw, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        let st = wid.map_or(WidgetState::NORMAL.disabled(true), |id| {
            WidgetState::from_input(id, input)
        });
        draw_mixed_scrub_field(
            ctx,
            Rect::new(cx, y + 14.0, cw, 20.0),
            val,
            is_mixed,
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
    let title_w = if right.is_some() { w * 0.54 } else { w };
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_12,
        Rect::new(x, y, title_w, 16.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    if let Some(r) = right {
        ctx.text.draw_label(
            r,
            &type_scale::CAPTION_10,
            Rect::new(x + w * 0.56, y, w * 0.44, 16.0),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }
}

fn draw_3col_mixed_fields(
    ctx: &mut PaintCtx<'_>,
    x: f32,
    y: f32,
    w: f32,
    cols: [(&str, &str, bool); 3],
) {
    let gap = 5.0;
    let cw = (w - gap * 2.0) / 3.0;
    let pal = ctx.palette;
    for (i, &(label, val, is_mixed)) in cols.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        ctx.text.draw_label(
            label,
            &type_scale::CAPTION_10,
            Rect::new(cx, y, cw, 13.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_mixed_scrub_field(
            ctx,
            Rect::new(cx, y + 14.0, cw, 20.0),
            val,
            is_mixed,
            TextAlign::Start,
            WidgetState::NORMAL,
        );
    }
}

fn clip_position(vm: &StudioViewModel, tick: f64) -> String {
    let (bar, beat, sub) = vm.measure_at(tick).position(tick);
    format!("{bar}.{beat}.{sub}")
}

fn clip_duration(vm: &StudioViewModel, start: f64, duration: f64) -> String {
    let origin = vm.measure_at(start);
    let elapsed = origin.start + duration.max(0.0);
    let (bar, beat, sub) = vm.measure_at(elapsed).position(elapsed);
    format!(
        "{}.{}.{}",
        bar.saturating_sub(origin.index + 1),
        beat - 1,
        sub - 1
    )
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

#[cfg(test)]
mod tests {
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};

    use super::*;
    use crate::snapshot::{
        format_hybrid_input_label, histogram_apply_humanize, histogram_apply_offset,
        histogram_apply_spread, ClipVm, MidiNoteVm, TrackVm, HISTOGRAM_BINS,
    };

    #[test]
    fn inspector_times_follow_the_midi_editors_project_measures() {
        use purloom_core::{Command as Edit, History, Meter, MeterMap, Project, Tick};
        use purloom_ui_core::PPQ;
        let mut project = Project::new();
        let meter_map = MeterMap::new(&[
            (Tick::ZERO, Meter::new(4, 4).unwrap()),
            (Tick(7680), Meter::new(3, 4).unwrap()),
            (Tick(13440), Meter::new(6, 8).unwrap()),
        ])
        .unwrap();
        History::new()
            .do_(&mut project, Edit::SetMeterMap { meter_map })
            .unwrap();
        let vm = StudioViewModel::from_project(&project, None);
        assert_eq!(clip_duration(&vm, 0., 20. * PPQ), "6.0.0");
        assert_eq!(clip_position(&vm, 14. * PPQ), "5.1.1");
        assert_eq!(clip_position(&vm, 16.5 * PPQ), "5.6.1");
        assert_eq!(clip_duration(&vm, 14. * PPQ, 2.75 * PPQ), "0.5.2");
        assert_eq!(clip_duration(&vm, 11. * PPQ, 3.75 * PPQ), "1.1.2");
        assert_eq!(clip_duration(&vm, 1.5 * PPQ, 2.5 * PPQ), "0.2.2");
    }

    #[test]
    fn histogram_summary_bins_and_transforms_cover_mixed_and_uniform_distributions() {
        let uniform = HistogramSummaryVm::from_samples(&[100.0, 100.0, 100.0], 0.0, 127.0);
        assert_eq!(uniform.count, 3);
        assert!(!uniform.is_mixed);
        assert!((uniform.min - 100.0).abs() < 1e-4);
        assert!((uniform.max - 100.0).abs() < 1e-4);
        assert!((uniform.mean - 100.0).abs() < 1e-4);
        assert_eq!(uniform.bin_counts.iter().sum::<u32>(), 3);

        let mixed = HistogramSummaryVm::from_samples(&[20.0, 60.0, 100.0, 120.0], 0.0, 127.0);
        assert_eq!(mixed.count, 4);
        assert!(mixed.is_mixed);
        assert!((mixed.min - 20.0).abs() < 1e-4);
        assert!((mixed.max - 120.0).abs() < 1e-4);
        assert!((mixed.mean - 75.0).abs() < 1e-4);
        assert_eq!(mixed.bin_counts.iter().sum::<u32>(), 4);
        assert_eq!(mixed.buckets.len(), HISTOGRAM_BINS);
        assert!(mixed.buckets.iter().any(|&b| (b - 1.0).abs() < 1e-4));

        let shifted = histogram_apply_offset(&[20.0, 100.0, 125.0], 10.0, 0.0, 127.0);
        assert_eq!(shifted, vec![30.0, 110.0, 127.0]);

        let collapsed = histogram_apply_spread(&[40.0, 100.0], 0.0, 0.0, 127.0);
        assert!((collapsed[0] - 70.0).abs() < 1e-4);
        assert!((collapsed[1] - 70.0).abs() < 1e-4);

        let humanized = histogram_apply_humanize(&[80.0, 80.0, 80.0], 10.0, 42, 0.0, 127.0);
        assert_eq!(humanized.len(), 3);
        assert!(humanized.iter().all(|&v| (70.0..=90.0).contains(&v)));
        assert!(humanized[0] != humanized[1] || humanized[1] != humanized[2]);
    }

    #[test]
    fn multi_select_mixed_state_detection_and_all_five_themes_paint_cleanly() {
        let mut vm = StudioViewModel::empty(Some("Multi-Select Inspector Test"));
        vm.view_mode = ViewMode::Edit;
        vm.tracks = vec![
            TrackVm {
                id: 1,
                name: "Hybrid Lead".into(),
                kind: TrackKindVm::AudioOrInstrument,
                input_label: format_hybrid_input_label("MIDI 2", "立体声输入 3–4"),
                routing_label: "Master".into(),
                gain_db: -3.0,
                pan: -0.2,
                ..TrackVm::default()
            },
            TrackVm {
                id: 2,
                name: "Bass".into(),
                kind: TrackKindVm::Midi,
                input_label: "全部 MIDI · 通道 1".into(),
                routing_label: "Master".into(),
                gain_db: -6.0,
                pan: 0.0,
                ..TrackVm::default()
            },
        ];
        vm.selected_track_id = 1;
        vm.clips = vec![
            ClipVm {
                id: 10,
                track_id: 1,
                title: "Clip A".into(),
                kind: ClipKindVm::Midi,
                start_tick: 0.0,
                length_ticks: 3840.0,
                gain_db: 0.0,
                transpose: 0,
                loop_enabled: true,
                ..ClipVm::default()
            },
            ClipVm {
                id: 11,
                track_id: 1,
                title: "Clip B".into(),
                kind: ClipKindVm::Midi,
                start_tick: 3840.0,
                length_ticks: 3840.0,
                gain_db: -4.5,
                transpose: 7,
                loop_enabled: false,
                ..ClipVm::default()
            },
        ];
        vm.selected_clip_id = 10;
        vm.midi_notes = vec![
            MidiNoteVm {
                id: 100,
                start_beat: 0.02,
                len_beats: 0.5,
                pitch: 60,
                velocity: 72,
                selected: true,
                ..MidiNoteVm::default()
            },
            MidiNoteVm {
                id: 101,
                start_beat: 0.98,
                len_beats: 1.0,
                pitch: 67,
                velocity: 114,
                selected: true,
                ..MidiNoteVm::default()
            },
        ];
        vm.selected_note_ids = vec![100, 101];
        vm.refresh_multi_select_summary();

        assert_eq!(vm.multi_select.notes.count, 2);
        assert!(vm.multi_select.notes.velocity.is_mixed);
        assert!(vm.multi_select.notes.pitch.is_mixed);
        assert!(!vm.multi_select.notes.release_velocity.is_mixed);
        assert!(vm.multi_select.notes.timing_offset.is_mixed);
        assert!(vm.multi_select.notes.duration.is_mixed);

        let rect = Rect::new(0.0, 0.0, 240.0, 820.0);
        let ws = Workspace::default();
        let input = InputState::default();
        let layout = layout_inspector_for(rect, &vm, &ws);
        assert_eq!(layout.hist_targets.len(), 4);
        assert!(!layout.hist_canvas.is_empty());
        assert!(!layout.hist_offset.is_empty());
        assert!(!layout.hist_spread.is_empty());
        assert!(!layout.hist_humanize.is_empty());
        assert!(!layout.io_midi_in.is_empty());
        assert!(!layout.io_audio_in.is_empty());

        let mut hits = HitStack::default();
        register_inspector_hits(&layout, &mut hits);
        assert!(hits.get(ID_INSP_HIST_CANVAS).is_some());
        assert!(hits.get(ID_INSP_HIST_OFFSET).is_some());
        assert!(hits.get(ID_INSP_IO_MIDI_IN).is_some());
        assert!(hits.get(ID_INSP_IO_AUDIO_IN).is_some());
        assert!(hits.get(ID_INSP_IO_IN).is_none());

        let mut text = TextEngine::bundled_only();
        for theme in ThemeId::ALL {
            let craft = ThemeCraft::for_theme(theme);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_inspector(&mut ctx, rect, &layout, &vm, &ws, &input);
            assert!(
                cmds.iter().any(|c| matches!(c, Command::Line { .. })),
                "expected mixed-state diagonal striping & histogram markers in {theme:?}"
            );
        }

        // Verify Clip multi-selection & Track multi-selection also compute mixed-state histograms
        vm.view_mode = ViewMode::Arrange;
        vm.selected_clip_ids = vec![10, 11];
        vm.refresh_multi_select_summary();
        assert!(vm.multi_select.clips.start_mixed);
        assert!(vm.multi_select.clips.gain_db.is_mixed);
        assert!(vm.multi_select.clips.transpose.is_mixed);
        assert!(vm.multi_select.clips.loop_enabled_mixed);
        let clip_layout = layout_inspector_for(rect, &vm, &ws);
        assert!(clip_layout.hist_targets.is_empty());
        assert!(clip_layout.hist_canvas.is_empty());

        vm.selected_clip_ids.clear();
        vm.selected_track_ids = vec![1, 2];
        vm.refresh_multi_select_summary();
        assert!(vm.multi_select.tracks.kind_mixed);
        assert!(vm.multi_select.tracks.gain_db.is_mixed);
        assert!(vm.multi_select.tracks.input_mixed);
        let (m_in, a_in) = split_hybrid_input_labels(&vm.tracks[0].input_label);
        assert_eq!(m_in, "MIDI 2");
        assert_eq!(a_in, "立体声输入 3–4");
    }

    #[test]
    fn inspector_empty_selection_does_not_edit_first_clip() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let audio = vm
            .clips
            .iter()
            .find(|c| c.kind == ClipKindVm::Audio)
            .unwrap();
        vm.selected_track_id = audio.track_id;
        vm.selected_clip_id = audio.id;
        vm.selected_clip_ids = vec![audio.id];
        let mut wb = crate::V2Workbench::bundled_for_tests(vm);
        wb.workspace.left_open = true;
        wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        let gain = wb.hits.get(ID_INSP_CLIP_GAIN).unwrap().rect.center();
        let original = wb.vm.clips[0].gain_db;
        wb.vm.selected_clip_id = 0;
        wb.vm.selected_clip_ids.clear();
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[wheel_at(gain)]);
        assert_eq!(wb.vm.clips[0].gain_db, original);
        assert!(!out
            .actions
            .iter()
            .any(|a| matches!(a, crate::V2Action::SetClipProperties { .. })));
        for id in [ID_INSP_CLIP_LOOP, ID_INSP_CLIP_GAIN, ID_INSP_CLIP_TRANSPOSE] {
            assert!(wb.hits.get(id).is_none(), "{id:?}");
        }
        assert!(wb.hits.get(ID_INSP_QUANTIZE).is_some());
        assert!(wb.hits.get(ID_INSP_GROOVE).is_some());
    }

    fn wheel_at(pos: purloom_gfx::Point) -> purloom_ui_core::InputEvent {
        purloom_ui_core::InputEvent::Wheel {
            pos,
            delta: purloom_gfx::Point::new(0.0, 1.0),
            mods: purloom_ui_core::Modifiers::default(),
        }
    }

    #[test]
    fn inspector_comp_never_changes_global_groove_or_opens_quantize() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let audio = vm
            .clips
            .iter()
            .find(|c| c.kind == ClipKindVm::Audio)
            .unwrap();
        vm.selected_track_id = audio.track_id;
        vm.selected_clip_id = audio.id;
        let mut wb = crate::V2Workbench::bundled_for_tests(vm);
        wb.workspace.left_open = true;
        wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        let pos = wb.hits.get(ID_INSP_GROOVE).unwrap().rect.center();
        let original = wb.vm.groove_pct;
        wb.set_view_mode(ViewMode::Comp);
        wb.workspace.left_open = true;
        let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[wheel_at(pos)]);
        assert_eq!(wb.vm.groove_pct, original);
        assert!(!out
            .actions
            .iter()
            .any(|a| matches!(a, crate::V2Action::SetGroovePct { .. })));
        for has_clip in [true, false] {
            if !has_clip {
                wb.vm.clips.clear();
                wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
            }
            assert!(wb.hits.get(ID_INSP_GROOVE).is_none());
            assert!(wb.hits.get(ID_INSP_QUANTIZE).is_none());
            assert_eq!(wb.hits.get(ID_INSP_CLIP_TRANSPOSE).is_some(), has_clip);
        }
    }

    #[test]
    fn inspector_selected_audio_midi_and_comp_target_the_displayed_clip() {
        for (mode, kind) in [
            (ViewMode::Arrange, ClipKindVm::Audio),
            (ViewMode::Arrange, ClipKindVm::Midi),
            (ViewMode::Comp, ClipKindVm::Audio),
        ] {
            let mut vm = crate::snapshot::test_fixture_vm();
            let clip = vm.clips.iter().rev().find(|c| c.kind == kind).unwrap();
            let id = clip.id;
            vm.selected_track_id = clip.track_id;
            vm.selected_track_ids = vec![vm.selected_track_id];
            vm.selected_clip_id = id;
            vm.selected_clip_ids = vec![id];
            let mut wb = crate::V2Workbench::bundled_for_tests(vm);
            wb.set_view_mode(mode);
            wb.workspace.left_open = true;
            wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
            let is_audio = kind == ClipKindVm::Audio;
            assert_eq!(wb.hits.get(ID_INSP_CLIP_LOOP).is_some(), is_audio);
            assert_eq!(wb.hits.get(ID_INSP_CLIP_GAIN).is_some(), is_audio);
            assert!(wb.hits.get(ID_INSP_CLIP_TRANSPOSE).is_some());
            let field = if is_audio {
                ID_INSP_CLIP_GAIN
            } else {
                ID_INSP_CLIP_TRANSPOSE
            };
            let pos = wb.hits.get(field).unwrap().rect.center();
            let out = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[wheel_at(pos)]);
            assert!(
                out.actions.iter().any(|a| matches!(
                    a,
                    crate::V2Action::SetClipProperties { clip_id, gain_db, transpose, .. }
                        if *clip_id == id && gain_db.is_some() == is_audio && transpose.is_some() != is_audio
                )),
                "{mode:?} {kind:?}"
            );
        }
    }

    #[test]
    fn inspector_short_window_keeps_both_scroll_panes_and_section_controls() {
        let vm = crate::snapshot::test_fixture_vm();
        let rect = Rect::new(8.0, 56.0, 220.0, 280.0);
        for left_tab in [LeftTab::Inspector, LeftTab::Track] {
            let ws = Workspace {
                left_tab,
                ..Workspace::default()
            };
            let layout = layout_inspector_for(rect, &vm, &ws);
            let mut hits = HitStack::default();
            register_inspector_hits(&layout, &mut hits);
            let upper = hits
                .get(WidgetId::named("inspector.upper"))
                .expect("scrollable selection");
            let lower = hits
                .get(WidgetId::named("inspector.lower"))
                .expect("scrollable track controls");
            assert!(upper.rect.bottom() < lower.rect.y);
            let toggle = hits
                .get(WidgetId::named("inspector.automation"))
                .expect("automation toggle");
            assert!(toggle.rect.y >= upper.rect.bottom() && toggle.rect.bottom() <= lower.rect.y);
            assert!(hits.get(ID_INSP_IO_OUT).is_some());
        }
    }

    #[test]
    fn inspector_scrolled_glyphs_stay_in_pane_and_clip_stack_balances() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.view_mode = ViewMode::Edit;
        let mut text = TextEngine::bundled_only();
        let theme = ThemeId::ALL[0];
        let craft = ThemeCraft::for_theme(theme);
        let rect = Rect::new(8.0, 56.0, 220.0, 280.0);
        for scale in [1.0, 1.5, 2.0] {
            text.set_scale(scale);
            let ws = Workspace {
                inspector_scroll: [39.0, 75.0],
                ..Workspace::default()
            };
            let layout = layout_inspector_for(rect, &vm, &ws);
            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(theme, &craft, &mut text, &mut cmds);
            paint_inspector(&mut ctx, rect, &layout, &vm, &ws, &InputState::default());
            let mut clips = Vec::new();
            for cmd in &cmds {
                match cmd {
                    Command::PushClip(r) | Command::PushRoundedClip { rect: r, .. } => {
                        clips.push(*r)
                    }
                    Command::PopClip => {
                        clips.pop().unwrap();
                    }
                    Command::Mask { y, mask, .. } if clips.len() >= 2 => {
                        let bound = clips[1].to_device(scale);
                        assert!(
                            *y >= bound.y
                                && i64::from(*y) + i64::from(mask.height()) <= bound.bottom()
                        );
                    }
                    _ => {}
                }
            }
            assert!(clips.is_empty());
        }
    }

    #[test]
    fn compact_inspector_hit_regions_never_exceed_rect_bounds() {
        let mut vm = crate::snapshot::test_fixture_vm();
        vm.view_mode = ViewMode::Edit;
        let ws = Workspace::default();
        for height in [800.0_f32 - 48.0 - 28.0 - 16.0, 768.0 - 48.0 - 28.0 - 16.0] {
            let rect = Rect::new(8.0, 56.0, 240.0, height);
            let layout = layout_inspector_for(rect, &vm, &ws);
            let mut hits = HitStack::default();
            register_inspector_hits(&layout, &mut hits);
            assert!(!hits.regions().is_empty());
            for region in hits.regions() {
                assert!(
                    region.rect.y >= rect.y - 0.01 && region.rect.bottom() <= rect.bottom() + 0.01,
                    "inspector hit {:?} exceeded bounds {rect:?}: {:?}",
                    region.id,
                    region.rect
                );
            }
        }
    }
}
