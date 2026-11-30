//! Bottom Dock (`设备 | 片段 | 混音台` tabs): Horizontal Device Chain cards or Night Mixer.

#[path = "device_cards.rs"]
mod cards;

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, BottomTab, CursorIcon, HitRegion, HitStack, InputState, Sense, TextAlign,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_icon, draw_layout_edit_outline, draw_pill_button, draw_segmented_control, draw_sheet,
    Icon, PaintCtx, PillVariant, SegmentItem, WidgetState,
};

use crate::mixer::{layout_mixer, paint_mixer, register_mixer_hits, MixerLayout};
use crate::snapshot::{DeviceKindVm, StudioViewModel};

pub const ID_TAB_DEVICES: WidgetId = WidgetId::named("dock.tab.devices");
pub const ID_TAB_CLIP: WidgetId = WidgetId::named("dock.tab.clip");
pub const ID_TAB_MIXER: WidgetId = WidgetId::named("dock.tab.mixer");
pub const ID_DEV_CARD_BASE: WidgetId = WidgetId::named("dock.dev.card");
pub const ID_DEV_BYPASS_BASE: WidgetId = WidgetId::named("dock.dev.bypass");
pub const ID_DEV_PARAM_BASE: WidgetId = WidgetId::named("dock.dev.param");
pub const ID_WAVE_BASE: WidgetId = WidgetId::named("dock.wave");
pub const ID_FILTER_BASE: WidgetId = WidgetId::named("dock.filter");

#[derive(Clone, Debug)]
pub struct DeviceCardLayout {
    pub device_id: u64,
    pub rect: Rect,
    pub bypass_dot: Rect,
    pub knob_rects: Vec<(u64, Rect)>,
    pub mode_rects: Vec<(u8, Rect)>,
}

#[derive(Clone, Debug, Default)]
pub struct DockLayout {
    pub header: Rect,
    pub tab_bar: Rect,
    pub tab_rects: [Rect; 3],
    pub body: Rect,
    pub cards: Vec<DeviceCardLayout>,
    pub mixer: Option<MixerLayout>,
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
        rect.x + 10.0,
        header.bottom() + 4.0,
        (rect.width - 20.0).max(0.0),
        (rect.height - header.height - 12.0).max(0.0),
    );

    if ws.bottom_tab == BottomTab::Mixer {
        return DockLayout {
            header,
            tab_bar,
            tab_rects,
            body,
            cards: Vec::new(),
            mixer: Some(layout_mixer(body, vm)),
        };
    }

    let gap = 14.0;
    let weights = [0.24_f32, 0.26, 0.31, 0.19];
    let avail = (body.width - gap * (vm.devices.len().saturating_sub(1)) as f32).max(40.0);
    let mut x = body.x;
    let mut cards_out = Vec::with_capacity(vm.devices.len());
    for (idx, dev) in vm.devices.iter().enumerate() {
        let w = (avail * weights.get(idx).copied().unwrap_or(0.24)).max(150.0);
        let card_r = Rect::new(x, body.y, w.min(body.right() - x).max(0.0), body.height);
        let bypass_dot = Rect::new(card_r.x + 10.0, card_r.y + 9.0, 14.0, 14.0);
        let mut knob_rects = Vec::new();
        let mut mode_rects = Vec::new();

        match dev.kind {
            DeviceKindVm::PolySynth | DeviceKindVm::Ladder24 => {
                let mode_y = card_r.y + card_r.height * 0.52;
                let mw = if dev.kind == DeviceKindVm::Ladder24 {
                    46.0
                } else {
                    34.0
                };
                for m in 0..4u8 {
                    mode_rects.push((
                        m,
                        Rect::new(card_r.x + 10.0 + m as f32 * (mw + 4.0), mode_y, mw, 20.0),
                    ));
                }
                let knob_y = mode_y + 24.0;
                let knob_h = (card_r.bottom() - knob_y - 6.0).clamp(48.0, 74.0);
                let kw = ((card_r.width - 16.0) / dev.params.len().max(1) as f32).max(28.0);
                for (pi, p) in dev.params.iter().enumerate() {
                    knob_rects.push((
                        p.id,
                        Rect::new(card_r.x + 8.0 + pi as f32 * kw, knob_y, kw, knob_h),
                    ));
                }
            }
            DeviceKindVm::ParallelRack => {
                let macro_x = card_r.x + 20.0;
                let macro_w = (card_r.width * 0.43).max(96.0);
                let cell_w = macro_w * 0.5;
                let row_gap = 12.0;
                let avail_h = (card_r.height - 52.0 - row_gap).max(88.0);
                let cell_h = (avail_h * 0.5).clamp(48.0, 66.0);
                for (pi, p) in dev.params.iter().take(4).enumerate() {
                    let row = (pi / 2) as f32;
                    knob_rects.push((
                        p.id,
                        Rect::new(
                            macro_x + (pi % 2) as f32 * cell_w,
                            card_r.y + 44.0 + row * (cell_h + row_gap),
                            cell_w,
                            cell_h,
                        ),
                    ));
                }
            }
            DeviceKindVm::TiltEq => {
                let mode_y = card_r.y + card_r.height * 0.52;
                mode_rects.push((0, Rect::new(card_r.x + 10.0, mode_y, 54.0, 20.0)));
                mode_rects.push((1, Rect::new(card_r.x + 68.0, mode_y, 62.0, 20.0)));
                let knob_y = mode_y + 24.0;
                let knob_h = (card_r.bottom() - knob_y - 6.0).clamp(48.0, 74.0);
                let kw = ((card_r.width - 16.0) / dev.params.len().max(1) as f32).max(28.0);
                for (pi, p) in dev.params.iter().enumerate() {
                    knob_rects.push((
                        p.id,
                        Rect::new(card_r.x + 8.0 + pi as f32 * kw, knob_y, kw, knob_h),
                    ));
                }
            }
        }
        cards_out.push(DeviceCardLayout {
            device_id: dev.id,
            rect: card_r,
            bypass_dot,
            knob_rects,
            mode_rects,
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
        register_mixer_hits(mixer, hits);
        return;
    }
    for card in &layout.cards {
        hits.add(
            HitRegion::new(
                ID_DEV_CARD_BASE.child(card.device_id),
                card.rect,
                Sense::CLICK,
            )
            .layer(ZLayer::Base),
        );
        hits.add(
            HitRegion::new(
                ID_DEV_BYPASS_BASE.child(card.device_id),
                card.bypass_dot,
                Sense::CLICK,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer)
            .slop(4.0),
        );
        for &(pid, kr) in &card.knob_rects {
            hits.add(
                HitRegion::new(
                    ID_DEV_PARAM_BASE.child(pid),
                    kr,
                    Sense::CLICK | Sense::DRAG | Sense::SCROLL | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeNs)
                .slop(4.0),
            );
        }
        for &(m, mr) in &card.mode_rects {
            let id = if card.device_id == 1 {
                ID_WAVE_BASE.child(u64::from(m))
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
        let mut x = layout.header.right() - 12.0;
        let hy = layout.header.y + 6.0;
        for (lbl, w) in [("输入/输出", 76.0), ("发送", 46.0), ("插入", 46.0)] {
            x -= w + 4.0;
            draw_pill_button(
                ctx,
                Rect::new(x, hy, w, 22.0),
                Some(lbl),
                None,
                PillVariant::Neutral,
                WidgetState::NORMAL.active(true),
            );
        }
    } else {
        let dot_x = layout.tab_bar.right() + 14.0;
        ctx.cmds.push(Command::Circle {
            center: Point::new(dot_x, layout.header.center().y),
            radius: 3.0,
            color: track_color,
        });
        let tr_name = vm.selected_track().map_or("Keys", |t| t.name.as_str());
        ctx.text.draw_label(
            tr_name,
            &type_scale::LABEL_12,
            Rect::new(dot_x + 8.0, layout.header.y, 44.0, layout.header.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let cnt = format!("{} 个设备", vm.devices.len());
        ctx.text.draw_label(
            &cnt,
            &type_scale::SMALL_10_5,
            Rect::new(dot_x + 54.0, layout.header.y, 80.0, layout.header.height),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }

    if let Some(mixer) = &layout.mixer {
        paint_mixer(ctx, layout.body, mixer, vm, input);
    } else {
        for (idx, card) in layout.cards.iter().enumerate() {
            if let Some(dev) = vm.devices.iter().find(|d| d.id == card.device_id) {
                cards::paint_device_card(ctx, card, dev, vm, track_color, input);
                if idx + 1 < layout.cards.len() {
                    draw_icon(
                        Icon::Plus,
                        Rect::new(card.rect.right() + 2.0, card.rect.y + 10.0, 10.0, 10.0),
                        pal.muted,
                        ctx.cmds,
                    );
                }
            }
        }
    }
    ctx.cmds.push(Command::PopClip);
}
