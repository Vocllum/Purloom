//! Bottom Dock (`设备 | 片段 | 混音台` tabs): Horizontal Device Chain cards or Night Mixer.

#[path = "device_cards.rs"]
mod cards;

pub use cards::{
    apply_eq_band_double_click, apply_eq_band_drag, apply_eq_band_wheel, clamp_eq_freq_hz,
    clamp_eq_gain_db, clamp_eq_q, eq_display_rect, eq_freq_hz_to_x, eq_gain_db_to_y,
    eq_node_center_for_device, eq_plot_rect, eq_x_to_freq_hz, eq_y_to_gain_db,
    parallel_chain_row_rects, EqBandTarget, EqCurveInteractiveState, EqDragSession,
    EQ_FREQ_MAX_HZ, EQ_FREQ_MIN_HZ, EQ_GAIN_MAX_DB, EQ_GAIN_MIN_DB, EQ_Q_MAX, EQ_Q_MIN,
};

use purloom_gfx::{Color, Command, HighFreqOverlay, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, BottomTab, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign,
    WidgetId, Workspace, ZLayer, PPQ, SMALL_TARGET_SLOP,
};
use purloom_widgets::{
    draw_icon, draw_knob, draw_layout_edit_outline, draw_pill_button, draw_segmented_control,
    draw_sheet, draw_well, Icon, KnobSpec, KnobStyle, PaintCtx, PillVariant, SegmentItem,
    WidgetState,
};

use crate::mixer::{
    layout_mixer, paint_mixer_with_overlay, register_mixer_hits, MixerLayout,
};
use crate::snapshot::{ClipKindVm, DeviceKindVm, StudioViewModel};

pub const ID_TAB_DEVICES: WidgetId = WidgetId::named("dock.tab.devices");
pub const ID_TAB_CLIP: WidgetId = WidgetId::named("dock.tab.clip");
pub const ID_TAB_MIXER: WidgetId = WidgetId::named("dock.tab.mixer");
pub const ID_DEV_CARD_BASE: WidgetId = WidgetId::named("dock.dev.card");
pub const ID_DEV_BYPASS_BASE: WidgetId = WidgetId::named("dock.dev.bypass");
pub const ID_DEV_PARAM_BASE: WidgetId = WidgetId::named("dock.dev.param");
pub const ID_DEV_PRESET_BASE: WidgetId = WidgetId::named("dock.dev.preset");
pub const ID_WAVE_BASE: WidgetId = WidgetId::named("dock.wave");
pub const ID_FILTER_BASE: WidgetId = WidgetId::named("dock.filter");
pub const ID_EQ_CURVE_BASE: WidgetId = WidgetId::named("dock.eq.curve");
pub const ID_EQ_NODE_BASE: WidgetId = WidgetId::named("dock.eq.node");
pub const ID_MIX_TOGGLE_IO: WidgetId = WidgetId::named("dock.mix.io");
pub const ID_MIX_TOGGLE_SENDS: WidgetId = WidgetId::named("dock.mix.sends");
pub const ID_MIX_TOGGLE_INSERTS: WidgetId = WidgetId::named("dock.mix.inserts");
pub const ID_CLIP_DOCK_GAIN: WidgetId = WidgetId::named("dock.clip.gain");
pub const ID_CLIP_DOCK_TRANSPOSE: WidgetId = WidgetId::named("dock.clip.transpose");
pub const ID_CLIP_DOCK_FADE_IN: WidgetId = WidgetId::named("dock.clip.fade_in");
pub const ID_CLIP_DOCK_FADE_OUT: WidgetId = WidgetId::named("dock.clip.fade_out");
pub const ID_CLIP_DOCK_LOOP: WidgetId = WidgetId::named("dock.clip.loop");
pub const ID_CLIP_DOCK_OPEN_EDIT: WidgetId = WidgetId::named("dock.clip.open_edit");

#[derive(Clone, Debug)]
pub struct DeviceCardLayout {
    pub device_id: u64,
    pub rect: Rect,
    pub bypass_dot: Rect,
    pub preset_rect: Rect,
    pub knob_rects: Vec<(u64, Rect)>,
    pub mode_rects: Vec<(u8, Rect)>,
    pub eq_curve_rect: Option<Rect>,
    pub eq_node_rects: Vec<(usize, Rect)>,
    pub is_poly_synth: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClipDockLayout {
    pub clip_id: u64,
    pub gain_knob: Rect,
    pub transpose_knob: Rect,
    pub fade_in_knob: Rect,
    pub fade_out_knob: Rect,
    pub loop_btn: Rect,
    pub open_edit_btn: Rect,
}

/// Shared column geometry for `ParallelRack` (`(macro_x, macro_w, chains_x, chains_w)`).
/// Guarantees `macro_x + macro_w + 6.0 <= chains_x` and `chains_x + chains_w <= card_r.right() - 8.0`
/// (when `card_r.width >= 22.0`), with zero overflow across widths.
pub fn parallel_columns(card_r: Rect) -> (f32, f32, f32, f32) {
    let pad = 8.0_f32.min((card_r.width * 0.25).max(0.0));
    let macro_x = card_r.x + pad;
    let inner_w = (card_r.width - pad * 2.0).max(0.0);
    let col_gap = 6.0;
    if inner_w <= col_gap {
        let chains_x = (macro_x + inner_w).min(card_r.right());
        return (macro_x, inner_w, chains_x, 0.0);
    }
    let avail = inner_w - col_gap;
    let macro_w = if avail >= 168.0 {
        let max_macro_w = (avail - 96.0).max(72.0);
        (card_r.width * 0.30).clamp(72.0, max_macro_w)
    } else if inner_w >= 100.0 {
        (card_r.width * 0.34).clamp(32.0_f32.min(avail * 0.45), avail * 0.45)
    } else {
        avail * 0.42
    };
    let chains_x = macro_x + macro_w + col_gap;
    let chains_w = (avail - macro_w).max(0.0);
    (macro_x, macro_w, chains_x, chains_w)
}

#[derive(Clone, Debug, Default)]
pub struct DockLayout {
    pub header: Rect,
    pub tab_bar: Rect,
    pub tab_rects: [Rect; 3],
    pub body: Rect,
    pub cards: Vec<DeviceCardLayout>,
    pub mixer: Option<MixerLayout>,
    pub mixer_toggles: [Rect; 3],
    pub clip_editor: Option<ClipDockLayout>,
}

fn layout_clip_dock(body: Rect, vm: &StudioViewModel) -> Option<ClipDockLayout> {
    let clip = vm
        .selected_clip()
        .or_else(|| vm.clips.first())?;
    let pad = 10.0;
    let ky = body.y + 52.0;
    let kh = (body.height - 62.0).clamp(36.0, 82.0);
    let kw = ((body.width - 260.0) / 4.0).clamp(48.0, 96.0);
    let kx = body.x + pad;
    let btn_x = (kx + kw * 4.0 + 18.0).min((body.right() - 160.0).max(kx + 8.0));
    Some(ClipDockLayout {
        clip_id: clip.id,
        gain_knob: Rect::new(kx, ky, kw, kh),
        transpose_knob: Rect::new(kx + kw + 6.0, ky, kw, kh),
        fade_in_knob: Rect::new(kx + (kw + 6.0) * 2.0, ky, kw, kh),
        fade_out_knob: Rect::new(kx + (kw + 6.0) * 3.0, ky, kw, kh),
        loop_btn: Rect::new(btn_x, ky + 6.0, 74.0, 24.0),
        open_edit_btn: Rect::new(btn_x, ky + 38.0, 96.0, 24.0),
    })
}

pub fn layout_dock(rect: Rect, vm: &StudioViewModel, ws: &Workspace) -> DockLayout {
    let header = Rect::new(rect.x, rect.y, rect.width, 34.0);
    let tab_bar = Rect::new(header.x + 10.0, header.y + 5.0, 156.0, 24.0);
    let tw = (tab_bar.width - 4.0) / 3.0;
    let tab_rects = [
        Rect::new(tab_bar.x + 2.0, tab_bar.y + 2.0, tw, 20.0),
        Rect::new(tab_bar.x + 2.0 + tw, tab_bar.y + 2.0, tw, 20.0),
        Rect::new(tab_bar.x + 2.0 + tw * 2.0, tab_bar.y + 2.0, tw, 20.0),
    ];
    let body = Rect::new(
        rect.x + 8.0,
        header.bottom() + 4.0,
        (rect.width - 16.0).max(0.0),
        (rect.height - header.height - 12.0).max(0.0),
    );

    if ws.bottom_tab == BottomTab::Mixer {
        let mut tx = header.right() - 12.0;
        let hy = header.y + 6.0;
        let mut mixer_toggles = [Rect::ZERO; 3];
        for (idx, w) in [76.0_f32, 46.0, 46.0].into_iter().enumerate() {
            tx -= w + 4.0;
            mixer_toggles[idx] = Rect::new(tx, hy, w, 22.0);
        }
        return DockLayout {
            header,
            tab_bar,
            tab_rects,
            body,
            cards: Vec::new(),
            mixer: Some(layout_mixer(body, vm)),
            mixer_toggles,
            clip_editor: None,
        };
    }

    if ws.bottom_tab == BottomTab::Clip {
        return DockLayout {
            header,
            tab_bar,
            tab_rects,
            body,
            cards: Vec::new(),
            mixer: None,
            mixer_toggles: [Rect::ZERO; 3],
            clip_editor: layout_clip_dock(body, vm),
        };
    }

    let gap = 10.0;
    let avail = (body.width - gap * (vm.devices.len().saturating_sub(1)) as f32).max(0.0);
    let is_showcase_4 = vm.devices.len() == 4
        && vm
            .devices
            .iter()
            .any(|d| d.kind == DeviceKindVm::ParallelRack);
    let raw_weights: Vec<f32> = if is_showcase_4 {
        vec![0.225, 0.265, 0.31, 0.20]
    } else {
        vm.devices
            .iter()
            .map(|d| {
                let extra = match d.kind {
                    DeviceKindVm::Ladder24 => 0.8,
                    DeviceKindVm::ParallelRack => 2.0,
                    _ => 0.0,
                };
                (d.params.len().clamp(2, 6) as f32)
                    + if d.params.len() > 4 { 1.5 } else { 0.0 }
                    + extra
            })
            .collect()
    };
    let total_w: f32 = raw_weights.iter().sum::<f32>().max(1.0);
    let mut x = body.x;
    let mut cards_out = Vec::with_capacity(vm.devices.len());
    for (idx, dev) in vm.devices.iter().enumerate() {
        let share = avail * (raw_weights[idx] / total_w);
        let w = if !is_showcase_4 && vm.devices.len() <= 2 {
            share.min(320.0)
        } else {
            share
        };
        let card_x = x.min(body.right());
        let card_w = w.min((body.right() - card_x).max(0.0));
        let card_r = Rect::new(card_x, body.y, card_w, body.height);
        let bypass_dot = Rect::new(
            (card_r.x + 10.0).min(card_r.right()),
            card_r.y + 9.0,
            14.0_f32.min((card_r.width - 10.0).max(0.0)),
            14.0_f32.min((card_r.height - 9.0).max(0.0)),
        );
        let preset_rect = if card_r.width >= 90.0 {
            let min_px = card_r.center().x + SMALL_TARGET_SLOP + 2.0;
            let px = (card_r.x + card_r.width * 0.58).max(min_px);
            let pw = (card_r.right() - 6.0 - px).max(0.0);
            if pw >= 16.0 {
                Rect::new(px, card_r.y + 5.0, pw, 22.0)
            } else {
                Rect::ZERO
            }
        } else {
            Rect::ZERO
        };
        let mut knob_rects = Vec::new();
        let mut mode_rects = Vec::new();
        let is_poly_synth = dev.kind == DeviceKindVm::PolySynth;

        match &dev.kind {
            DeviceKindVm::PolySynth | DeviceKindVm::Ladder24 => {
                let mode_y = card_r.y + card_r.height * 0.52;
                let (mode_pad, mode_gap, max_mw) = if dev.kind == DeviceKindVm::Ladder24 {
                    (6.0, 3.0, 54.0)
                } else {
                    (8.0, 3.0, 26.0)
                };
                let mw =
                    ((card_r.width - mode_pad * 2.0 - mode_gap * 3.0).max(0.0) / 4.0).min(max_mw);
                if mw >= 4.0 && mode_y + 20.0 <= card_r.bottom() {
                    for m in 0..4u8 {
                        mode_rects.push((
                            m,
                            Rect::new(
                                card_r.x + mode_pad + m as f32 * (mw + mode_gap),
                                mode_y,
                                mw,
                                20.0,
                            ),
                        ));
                    }
                }
                let knob_y = mode_y + 24.0;
                let knob_h = (card_r.bottom() - knob_y - 4.0).clamp(0.0, 76.0);
                let pad_x = if card_r.width < 48.0 { 2.0 } else { 4.0 };
                let inner_w = (card_r.width - pad_x * 2.0).max(0.0);
                let kw = inner_w / dev.params.len().max(1) as f32;
                if inner_w >= 8.0 && knob_h >= 12.0 && kw >= 2.0 {
                    for (pi, p) in dev.params.iter().enumerate() {
                        knob_rects.push((
                            p.id,
                            Rect::new(card_r.x + pad_x + pi as f32 * kw, knob_y, kw, knob_h),
                        ));
                    }
                }
            }
            DeviceKindVm::ParallelRack => {
                let (macro_x, macro_w, _, _) = parallel_columns(card_r);
                let cell_w = macro_w * 0.5;
                let row_gap = 10.0;
                let avail_h = (card_r.height - 52.0 - row_gap).max(0.0);
                let cell_h = (avail_h * 0.5).min(66.0);
                if cell_h >= 12.0 && cell_w >= 8.0 {
                    for (pi, p) in dev.params.iter().take(4).enumerate() {
                        let row = (pi / 2) as f32;
                        let ky = card_r.y + 44.0 + row * (cell_h + row_gap);
                        if ky + cell_h <= card_r.bottom() + 0.01 {
                            knob_rects.push((
                                p.id,
                                Rect::new(macro_x + (pi % 2) as f32 * cell_w, ky, cell_w, cell_h),
                            ));
                        }
                    }
                }
            }
            DeviceKindVm::TiltEq => {
                let mode_y = card_r.y + card_r.height * 0.52;
                let mode_pad = 6.0;
                let mode_gap = 4.0;
                let bw = ((card_r.width - mode_pad * 2.0 - mode_gap).max(0.0) / 2.0).min(64.0);
                if bw >= 4.0 && mode_y + 20.0 <= card_r.bottom() {
                    mode_rects.push((0, Rect::new(card_r.x + mode_pad, mode_y, bw, 20.0)));
                    mode_rects.push((
                        1,
                        Rect::new(card_r.x + mode_pad + bw + mode_gap, mode_y, bw, 20.0),
                    ));
                }
                let knob_y = mode_y + 24.0;
                let knob_h = (card_r.bottom() - knob_y - 4.0).clamp(0.0, 76.0);
                let pad_x = if card_r.width < 48.0 { 2.0 } else { 4.0 };
                let inner_w = (card_r.width - pad_x * 2.0).max(0.0);
                let kw = inner_w / dev.params.len().max(1) as f32;
                if inner_w >= 8.0 && knob_h >= 12.0 && kw >= 2.0 {
                    for (pi, p) in dev.params.iter().enumerate() {
                        knob_rects.push((
                            p.id,
                            Rect::new(card_r.x + pad_x + pi as f32 * kw, knob_y, kw, knob_h),
                        ));
                    }
                }
            }
            DeviceKindVm::BasicSynth
            | DeviceKindVm::FmSynth
            | DeviceKindVm::WavetableSynth
            | DeviceKindVm::AudioRateFm
            | DeviceKindVm::ModMatrixVoice
            | DeviceKindVm::DrumKit
            | DeviceKindVm::DrumMachine
            | DeviceKindVm::PeakEq
            | DeviceKindVm::Compressor
            | DeviceKindVm::Chorus
            | DeviceKindVm::Delay
            | DeviceKindVm::FeedbackEcho
            | DeviceKindVm::Reverb
            | DeviceKindVm::Gain
            | DeviceKindVm::Generic { .. } => {
                let count = dev.params.len();
                if count > 0 {
                    let pad_x = if card_r.width < 64.0 { 4.0 } else { 8.0 };
                    let inner_w = (card_r.width - pad_x * 2.0).max(0.0);
                    let single_row = count == 1
                        || (count <= 4 && card_r.width >= count as f32 * 48.0 + 16.0);
                    let knob_top_off = if card_r.height < 110.0 {
                        30.0
                    } else if single_row {
                        72.0
                    } else {
                        70.0
                    };
                    let knob_top = card_r.y + knob_top_off;
                    let inner_h = (card_r.bottom() - knob_top - 4.0).max(0.0);
                    if inner_w >= 8.0 && inner_h >= 14.0 {
                        if single_row {
                            let kw = inner_w / count as f32;
                            let knob_h = inner_h.min(82.0);
                            if kw >= 2.0 {
                                for (pi, p) in dev.params.iter().enumerate() {
                                    knob_rects.push((
                                        p.id,
                                        Rect::new(
                                            card_r.x + pad_x + pi as f32 * kw,
                                            knob_top,
                                            kw,
                                            knob_h,
                                        ),
                                    ));
                                }
                            }
                        } else {
                            let max_cols = ((inner_w / 32.0).floor() as usize).clamp(2, 6);
                            let cols = if count <= 8 {
                                count.div_ceil(2).max(1)
                            } else {
                                max_cols.min(count)
                            };
                            let rows = count.div_ceil(cols).max(1);
                            let row_gap = if inner_h < 40.0 || rows > 2 { 2.0 } else { 6.0 };
                            let avail_h = (inner_h - row_gap * rows.saturating_sub(1) as f32).max(0.0);
                            let row_h = (avail_h / rows as f32).min(70.0);
                            let kw = inner_w / cols as f32;
                            if row_h >= 6.0 && kw >= 2.0 {
                                for (pi, p) in dev.params.iter().enumerate() {
                                    let row = (pi / cols) as f32;
                                    let col = (pi % cols) as f32;
                                    knob_rects.push((
                                        p.id,
                                        Rect::new(
                                            card_r.x + pad_x + col * kw,
                                            knob_top + row * (row_h + row_gap),
                                            kw,
                                            row_h,
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        let eq_curve_rect = cards::eq_display_rect(card_r, &dev.kind);
        let eq_node_rects = if let Some(eq_r) = eq_curve_rect {
            let c = cards::eq_node_center_for_device(dev, eq_r);
            let half = 8.0_f32.min(eq_r.width * 0.45).min(eq_r.height * 0.45);
            let nx = (c.x - half).clamp(eq_r.x, (eq_r.right() - half * 2.0).max(eq_r.x));
            let ny = (c.y - half).clamp(eq_r.y, (eq_r.bottom() - half * 2.0).max(eq_r.y));
            vec![(0usize, Rect::new(nx, ny, half * 2.0, half * 2.0))]
        } else {
            Vec::new()
        };
        cards_out.push(DeviceCardLayout {
            device_id: dev.id,
            rect: card_r,
            bypass_dot,
            preset_rect,
            knob_rects,
            mode_rects,
            eq_curve_rect,
            eq_node_rects,
            is_poly_synth,
        });
        x += w + gap;
    }

    DockLayout {
        header,
        tab_bar,
        tab_rects,
        body,
        cards: cards_out,
        mixer: None,
        mixer_toggles: [Rect::ZERO; 3],
        clip_editor: None,
    }
}

pub fn register_dock_hits(layout: &DockLayout, hits: &mut HitStack) {
    for (id, r) in [
        (ID_TAB_DEVICES, layout.tab_rects[0]),
        (ID_TAB_CLIP, layout.tab_rects[1]),
        (ID_TAB_MIXER, layout.tab_rects[2]),
    ] {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    if let Some(mixer) = &layout.mixer {
        for (id, r) in [
            (ID_MIX_TOGGLE_IO, layout.mixer_toggles[0]),
            (ID_MIX_TOGGLE_SENDS, layout.mixer_toggles[1]),
            (ID_MIX_TOGGLE_INSERTS, layout.mixer_toggles[2]),
        ] {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
        register_mixer_hits(mixer, hits);
        return;
    }
    if let Some(clip) = &layout.clip_editor {
        for (id, r) in [
            (ID_CLIP_DOCK_GAIN, clip.gain_knob),
            (ID_CLIP_DOCK_TRANSPOSE, clip.transpose_knob),
            (ID_CLIP_DOCK_FADE_IN, clip.fade_in_knob),
            (ID_CLIP_DOCK_FADE_OUT, clip.fade_out_knob),
        ] {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::ResizeNs)
                    .auto_slop(),
            );
        }
        for (id, r) in [
            (ID_CLIP_DOCK_LOOP, clip.loop_btn),
            (ID_CLIP_DOCK_OPEN_EDIT, clip.open_edit_btn),
        ] {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
        return;
    }
    for card in &layout.cards {
        // Carve bypass_dot, preset_rect, and knob_rects (+ slop) out of ID_DEV_CARD_BASE
        // so small-target slop hits are never shadowed by exact card hits. Register body first
        // and header second so `HitStack::get(ID_DEV_CARD_BASE)` lands in the unobstructed header.
        let knobs_top = card
            .knob_rects
            .iter()
            .map(|(_, r)| r.y)
            .fold(card.rect.bottom(), f32::min);
        let body_h = (knobs_top - SMALL_TARGET_SLOP - (card.rect.y + 30.0)).max(0.0);
        if body_h > 4.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_CARD_BASE.child(card.device_id),
                    Rect::new(card.rect.x, card.rect.y + 30.0, card.rect.width, body_h),
                    Sense::CLICK,
                )
                .layer(ZLayer::Base),
            );
        }
        let header_x = (card.bypass_dot.right() + SMALL_TARGET_SLOP).min(card.rect.right());
        let header_right = if card.preset_rect.width > 0.0 {
            card.preset_rect.x - SMALL_TARGET_SLOP
        } else {
            card.rect.right()
        };
        if header_right > header_x + 2.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_CARD_BASE.child(card.device_id),
                    Rect::new(header_x, card.rect.y, header_right - header_x, 28.0),
                    Sense::CLICK,
                )
                .layer(ZLayer::Base),
            );
        }
        if let Some(eq_r) = card.eq_curve_rect {
            hits.add(
                HitRegion::new(
                    ID_EQ_CURVE_BASE.child(card.device_id),
                    eq_r,
                    Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Crosshair),
            );
            for &(band_idx, nr) in &card.eq_node_rects {
                hits.add(
                    HitRegion::new(
                        ID_EQ_NODE_BASE.child(card.device_id * 16 + band_idx as u64),
                        nr,
                        Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Grab)
                    .slop(SMALL_TARGET_SLOP),
                );
            }
        }
        hits.add(
            HitRegion::new(
                ID_DEV_BYPASS_BASE.child(card.device_id),
                card.bypass_dot,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .slop(SMALL_TARGET_SLOP),
        );
        if card.preset_rect.width > 0.0 {
            hits.add(
                HitRegion::new(
                    ID_DEV_PRESET_BASE.child(card.device_id),
                    card.preset_rect,
                    Sense::CLICK,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
            );
        }
        for &(pid, kr) in &card.knob_rects {
            hits.add(
                HitRegion::new(
                    ID_DEV_PARAM_BASE.child(pid),
                    kr,
                    Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs)
                .auto_slop(),
            );
        }
        for &(m, mr) in &card.mode_rects {
            let id = if card.is_poly_synth {
                ID_WAVE_BASE.child(card.device_id * 16 + u64::from(m))
            } else {
                ID_FILTER_BASE.child(card.device_id * 16 + u64::from(m))
            };
            hits.add(
                HitRegion::new(id, mr, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }
}

pub fn paint_dock(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &DockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    paint_dock_with_overlay(ctx, rect, layout, vm, ws, input, None);
}

pub(crate) fn paint_dock_with_overlay(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &DockLayout,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
    overlay: Option<&mut HighFreqOverlay>,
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

    let active_tab = match ws.bottom_tab {
        BottomTab::Devices => 0,
        BottomTab::Clip => 1,
        BottomTab::Mixer => 2,
    };
    let hovered = [ID_TAB_DEVICES, ID_TAB_CLIP, ID_TAB_MIXER]
        .iter()
        .position(|&id| input.hovered() == Some(id));
    let pressed = [ID_TAB_DEVICES, ID_TAB_CLIP, ID_TAB_MIXER]
        .iter()
        .position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        layout.tab_bar,
        &[
            SegmentItem::text("设备"),
            SegmentItem::text("片段"),
            SegmentItem::text("混音台"),
        ],
        active_tab,
        hovered,
        pressed,
        false,
    );

    let track_color = vm.track_color(vm.selected_track_id, ctx.theme);
    if ws.bottom_tab == BottomTab::Mixer {
        let toggles = [
            (ID_MIX_TOGGLE_IO, "输入/输出", vm.mixer_show_io),
            (ID_MIX_TOGGLE_SENDS, "发送", vm.mixer_show_sends),
            (ID_MIX_TOGGLE_INSERTS, "插入", vm.mixer_show_inserts),
        ];
        for (idx, (wid, lbl, active)) in toggles.into_iter().enumerate() {
            draw_pill_button(
                ctx,
                layout.mixer_toggles[idx],
                Some(lbl),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(wid, input).active(active),
            );
        }
    } else if ws.bottom_tab == BottomTab::Clip {
        let dot_x = layout.tab_bar.right() + 14.0;
        ctx.cmds.push(Command::Circle {
            center: Point::new(dot_x, layout.header.center().y),
            radius: 3.0,
            color: track_color,
        });
        let clip_name = vm
            .selected_clip()
            .or_else(|| vm.clips.first())
            .map_or("未选择片段", |c| c.title.as_str());
        ctx.text.draw_label(
            clip_name,
            &type_scale::LABEL_12,
            Rect::new(dot_x + 8.0, layout.header.y, 180.0, layout.header.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
    } else {
        let dot_x = layout.tab_bar.right() + 14.0;
        ctx.cmds.push(Command::Circle {
            center: Point::new(dot_x, layout.header.center().y),
            radius: 3.0,
            color: track_color,
        });
        let tr_name = vm.selected_track().map_or("未选择轨道", |t| t.name.as_str());
        let name_w = ctx
            .text
            .measure(tr_name, &type_scale::LABEL_12)
            .0
            .ceil()
            .clamp(24.0, 140.0);
        ctx.text.draw_label(
            tr_name,
            &type_scale::LABEL_12,
            Rect::new(dot_x + 8.0, layout.header.y, name_w, layout.header.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let cnt = format!("{} 个设备", vm.devices.len());
        ctx.text.draw_label(
            &cnt,
            &type_scale::SMALL_10_5,
            Rect::new(
                dot_x + 16.0 + name_w,
                layout.header.y,
                90.0,
                layout.header.height,
            ),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    if let Some(mixer) = &layout.mixer {
        paint_mixer_with_overlay(ctx, layout.body, mixer, vm, input, overlay);
    } else if let Some(clip_ed) = &layout.clip_editor {
        paint_clip_dock_editor(ctx, layout.body, clip_ed, vm, track_color, input);
    } else {
        for (idx, card) in layout.cards.iter().enumerate() {
            if let Some(dev) = vm.devices.iter().find(|d| d.id == card.device_id) {
                cards::paint_device_card(ctx, card, dev, vm, track_color, input);
                if idx + 1 < layout.cards.len() {
                    draw_icon(
                        Icon::Plus,
                        Rect::new(card.rect.right(), card.rect.y + 10.0, 10.0, 10.0),
                        pal.muted,
                        ctx.cmds,
                    );
                }
            }
        }
    }
    ctx.cmds.push(Command::PopClip);
}

fn paint_clip_dock_editor(
    ctx: &mut PaintCtx<'_>,
    body: Rect,
    clip_ed: &ClipDockLayout,
    vm: &StudioViewModel,
    track_color: Color,
    input: &InputState,
) {
    let pal = ctx.palette;
    draw_well(body, radius::CARD, Some(pal.raised), pal, ctx.cmds);
    let Some(clip) = vm
        .clips
        .iter()
        .find(|c| c.id == clip_ed.clip_id)
    else {
        return;
    };
    let is_midi = clip.kind == ClipKindVm::Midi;
    let start_beats = clip.start_tick / PPQ;
    let length_beats = clip.length_ticks / PPQ;
    let fade_in_beats = (clip.fade_in_ticks / PPQ) as f32;
    let fade_out_beats = (clip.fade_out_ticks / PPQ) as f32;
    let title = format!(
        "{} · {}  起 {:.1} 拍  长 {:.1} 拍",
        clip.title,
        if is_midi { "MIDI 片段" } else { "音频片段" },
        start_beats,
        length_beats
    );
    ctx.text.draw_label(
        &title,
        &type_scale::LABEL_12,
        Rect::new(body.x + 12.0, body.y + 10.0, (body.width - 24.0).max(40.0), 22.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let gain_n = ((clip.gain_db + 24.0) / 36.0).clamp(0.0, 1.0);
    let gain_txt = format!("{:+.1} dB", clip.gain_db);
    let trans_n = ((clip.transpose as f32 + 24.0) / 48.0).clamp(0.0, 1.0);
    let trans_txt = format!("{:+} st", clip.transpose);
    let fi_n = (fade_in_beats / 4.0).clamp(0.0, 1.0);
    let fi_txt = format!("{:.2} b", fade_in_beats);
    let fo_n = (fade_out_beats / 4.0).clamp(0.0, 1.0);
    let fo_txt = format!("{:.2} b", fade_out_beats);

    for (wid, rect, val, def, bip, lbl, ro) in [
        (ID_CLIP_DOCK_GAIN, clip_ed.gain_knob, gain_n, 24.0 / 36.0, true, "增益", gain_txt.as_str()),
        (ID_CLIP_DOCK_TRANSPOSE, clip_ed.transpose_knob, trans_n, 0.5, true, "移调", trans_txt.as_str()),
        (ID_CLIP_DOCK_FADE_IN, clip_ed.fade_in_knob, fi_n, 0.0, false, "淡入", fi_txt.as_str()),
        (ID_CLIP_DOCK_FADE_OUT, clip_ed.fade_out_knob, fo_n, 0.0, false, "淡出", fo_txt.as_str()),
    ] {
        let _ = draw_knob(
            ctx,
            rect,
            &KnobSpec::new(val, track_color)
                .default_value(def)
                .bipolar(bip)
                .style(KnobStyle::Standard)
                .label(lbl)
                .readout(ro),
            WidgetState::from_input(wid, input),
        );
    }
    draw_pill_button(
        ctx,
        clip_ed.loop_btn,
        Some(if clip.loop_enabled { "循环 开" } else { "循环 关" }),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_CLIP_DOCK_LOOP, input).active(clip.loop_enabled),
    );
    draw_pill_button(
        ctx,
        clip_ed.open_edit_btn,
        Some(if is_midi { "打开编辑器" } else { "打开编配" }),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_CLIP_DOCK_OPEN_EDIT, input),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{ControlPhase, DeviceParamVm, DeviceVm, V2Action};
    use purloom_ui_core::{TextEngine, ThemeCraft, ThemeId};
    use purloom_widgets::{FilterMode, OscWave};

    #[test]
    fn showcase_ladder_modes_and_knob_readouts_never_truncate_at_1440_and_1280_hidpi() {
        let vm = StudioViewModel::showcase();
        let ws = Workspace::default();
        let mut text = TextEngine::bundled_only();
        text.set_scale(1.5);
        let craft = ThemeCraft::for_theme(ThemeId::Night);
        let input = InputState::new();

        for (win_w, win_h) in [(1440.0_f32, 900.0_f32), (1280.0_f32, 720.0_f32)] {
            let left_w = ws.left_width.min(win_w * 0.28);
            let right_w = ws.right_width.min(win_w * 0.28);
            let mid_w = win_w - 16.0 - 16.0 - left_w - right_w;
            let dock_r = Rect::new(
                8.0 + left_w + 8.0,
                win_h - 32.0 - ws.bottom_height,
                mid_w,
                ws.bottom_height,
            );
            let dock_l = layout_dock(dock_r, &vm, &ws);
            assert_eq!(dock_l.cards.len(), 4);

            let ladder = dock_l
                .cards
                .iter()
                .find(|c| c.device_id == 2)
                .expect("Ladder 24 card");
            assert_eq!(ladder.mode_rects.len(), 4);
            for (i, lbl) in ["LP 24", "LP 12", "BP 12", "HP 24"].iter().enumerate() {
                let mr = ladder.mode_rects[i].1;
                let inner_w = (mr.width - 2.0 * (2.0_f32.min(mr.width * 0.1))).max(0.0);
                let style = cards::fitted_mode_label_style(&mut text, lbl, inner_w);
                let shaped = text.shape_line(lbl, &style, Some(inner_w));
                assert!(
                    !shaped.truncated,
                    "Ladder mode {lbl:?} truncated at {win_w}x{win_h}@1.5x (mr={mr:?}, inner_w={inner_w})"
                );
            }

            let tilt = dock_l
                .cards
                .iter()
                .find(|c| c.device_id == 4)
                .expect("Tilt EQ card");
            for (i, lbl) in ["Linear", "Natural"].iter().enumerate() {
                let mr = tilt.mode_rects[i].1;
                let inner_w = (mr.width - 2.0 * (2.0_f32.min(mr.width * 0.1))).max(0.0);
                let style = cards::fitted_mode_label_style(&mut text, lbl, inner_w);
                let shaped = text.shape_line(lbl, &style, Some(inner_w));
                assert!(
                    !shaped.truncated,
                    "Tilt mode {lbl:?} truncated at {win_w}x{win_h}@1.5x (mr={mr:?})"
                );
            }

            for card in &dock_l.cards {
                let dev = vm.devices.iter().find(|d| d.id == card.device_id).unwrap();
                for &(pid, kr) in &card.knob_rects {
                    let p = dev.params.iter().find(|p| p.id == pid).unwrap();
                    let ro_w = (kr.width - 2.0).max(0.0);
                    let style = cards::fitted_readout_style(&mut text, &p.readout, ro_w);
                    let shaped = text.shape_line(&p.readout, &style, Some(ro_w));
                    assert!(
                        !shaped.truncated,
                        "Knob readout {:?} on {} truncated at {win_w}x{win_h}@1.5x (kr={kr:?})",
                        p.readout,
                        dev.name
                    );
                }
                if let Some(eq_r) = card.eq_curve_rect {
                    assert!(
                        eq_r.x >= card.rect.x - 0.01
                            && eq_r.right() <= card.rect.right() + 0.01
                            && eq_r.y >= card.rect.y - 0.01
                            && eq_r.bottom() <= card.rect.bottom() + 0.01
                    );
                    for &(_, nr) in &card.eq_node_rects {
                        assert!(
                            nr.x >= eq_r.x - 0.01
                                && nr.right() <= eq_r.right() + 0.01
                                && nr.y >= eq_r.y - 0.01
                                && nr.bottom() <= eq_r.bottom() + 0.01
                        );
                    }
                }
            }

            let mut cmds = Vec::new();
            let mut ctx = PaintCtx::new(ThemeId::Night, &craft, &mut text, &mut cmds);
            paint_dock(&mut ctx, dock_r, &dock_l, &vm, &ws, &input);
            assert!(!cmds.is_empty());
        }
    }

    #[test]
    fn interactive_eq_band_node_hit_drag_wheel_and_double_click_clamps_domains() {
        let mut dev = DeviceVm {
            id: 77,
            name: "Peak EQ".into(),
            preset: "Init".into(),
            subtitle: "1.00 kHz · 0.0 dB".into(),
            kind: DeviceKindVm::PeakEq,
            enabled: true,
            osc_wave: OscWave::Sine,
            filter_mode: FilterMode::LowPass24,
            tilt_linear: true,
            params: vec![
                DeviceParamVm {
                    id: 77_000,
                    key: "freq".into(),
                    label: "Frequency".into(),
                    unit: "Hz".into(),
                    min: 20.0,
                    max: 20_000.0,
                    default: 0.5663233,
                    value: 0.5663233,
                    bipolar: false,
                    mod_range: None,
                    readout: "1.00 kHz".into(),
                },
                DeviceParamVm {
                    id: 77_001,
                    key: "q".into(),
                    label: "Q".into(),
                    unit: String::new(),
                    min: 0.1,
                    max: 40.0,
                    default: 0.3264411,
                    value: 0.3264411,
                    bipolar: false,
                    mod_range: None,
                    readout: "0.71".into(),
                },
                DeviceParamVm {
                    id: 77_002,
                    key: "gain_db".into(),
                    label: "Gain".into(),
                    unit: "dB".into(),
                    min: -24.0,
                    max: 24.0,
                    default: 0.5,
                    value: 0.5,
                    bipolar: true,
                    mod_range: None,
                    readout: "0.0 dB".into(),
                },
            ],
            presets: Vec::new(),
            active_param_page: 0,
        };
        let mut vm = StudioViewModel::empty(Some("EQ Test"));
        vm.devices.push(dev.clone());
        let ws = Workspace::default();
        let dock_r = Rect::new(0.0, 0.0, 420.0, 260.0);
        let dock_l = layout_dock(dock_r, &vm, &ws);
        let card = &dock_l.cards[0];
        let eq_r = card.eq_curve_rect.expect("PeakEq curve rect");
        let node_r = card.eq_node_rects[0].1;

        let mut hits = HitStack::new();
        register_dock_hits(&dock_l, &mut hits);
        let hit_node = hits.hit(node_r.center(), Sense::DRAG).expect("EQ node hit");
        assert_eq!(hit_node.id, ID_EQ_NODE_BASE.child(77 * 16));

        let mut state = EqCurveInteractiveState::default();
        assert_eq!(
            EqCurveInteractiveState::hit_test_band(card, node_r.center()),
            Some(0)
        );
        let sess = state
            .begin_drag(card, &dev, node_r.center())
            .expect("begin drag");

        // Drag far past top-right corner -> clamped to 20 kHz and +24 dB
        let far_top_right = Point::new(sess.plot_rect.right() + 50.0, sess.plot_rect.y - 50.0);
        let upd = state.update_drag(&mut dev, far_top_right, false);
        assert!(upd.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                param_key,
                value,
                phase: ControlPhase::Update,
                ..
            } if param_key == "freq" && (*value - 1.0).abs() < 1e-4
        )));
        assert!(upd.iter().any(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                param_key,
                value,
                phase: ControlPhase::Update,
                ..
            } if param_key == "gain_db" && (*value - 1.0).abs() < 1e-4
        )));

        // Drag far past bottom-left corner -> clamped to 20 Hz and -24 dB
        let far_bot_left = Point::new(sess.plot_rect.x - 50.0, sess.plot_rect.bottom() + 50.0);
        let _ = state.update_drag(&mut dev, far_bot_left, false);
        assert!(dev.params[0].value.abs() < 1e-4);
        assert!(dev.params[2].value.abs() < 1e-4);
        let end = state.end_drag(&dev);
        assert!(end.iter().all(|a| matches!(
            a,
            V2Action::SetDeviceParam {
                phase: ControlPhase::End,
                ..
            }
        )));

        // Wheel up repeatedly -> Q clamps strictly <= 18.0 (norm < 1.0 because max is 40.0)
        for _ in 0..40 {
            let w_acts = apply_eq_band_wheel(&mut dev, 5.0, false);
            assert_eq!(w_acts.len(), 1);
        }
        let max_q_norm = (18.0_f32 / 0.1).ln() / (40.0_f32 / 0.1).ln();
        assert!(
            (dev.params[1].value - max_q_norm).abs() < 1e-4,
            "Q exceeded 18.0 clamp: norm={}",
            dev.params[1].value
        );

        // Wheel down repeatedly -> Q clamps >= 0.1
        for _ in 0..40 {
            let _ = apply_eq_band_wheel(&mut dev, -5.0, false);
        }
        assert!(dev.params[1].value.abs() < 1e-4);

        // Double-click -> resets freq, Q, gain_db to defaults
        let rst = apply_eq_band_double_click(&mut dev);
        assert_eq!(rst.len(), 3);
        assert!((dev.params[0].value - dev.params[0].default).abs() < 1e-5);
        assert!((dev.params[1].value - dev.params[1].default).abs() < 1e-5);
        assert!((dev.params[2].value - dev.params[2].default).abs() < 1e-5);
        assert!(eq_r.width > 0.0);
    }
}
