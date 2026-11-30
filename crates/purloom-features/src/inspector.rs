//! Left 240px Inspector Sheet (`检查器 | 轨道`): selected clip card + colour swatch,
//! Edit-mode MPE note parameters, clip parameter grid, track I/O, devices list, sends, automation.

#[path = "inspector_sections.rs"]
mod sections;

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, LeftTab, Sense, TextAlign,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_color_swatch, draw_layout_edit_outline, draw_scrub_field, draw_segmented_control,
    draw_select_chip, draw_sheet, PaintCtx, SegmentItem, WidgetState,
};

use crate::snapshot::{StudioViewModel, ViewMode};

pub const ID_TAB_INSPECTOR: WidgetId = WidgetId::named("inspector.tab.inspector");
pub const ID_TAB_TRACK: WidgetId = WidgetId::named("inspector.tab.track");
pub const ID_CLIP_SWATCH: WidgetId = WidgetId::named("inspector.clip.swatch");
pub const ID_ADD_DEVICE: WidgetId = WidgetId::named("inspector.add_device");
pub const ID_ADD_SEND: WidgetId = WidgetId::named("inspector.add_send");
pub const ID_DEVICE_ROW_BASE: WidgetId = WidgetId::named("inspector.device");
pub const ID_SEND_KNOB_BASE: WidgetId = WidgetId::named("inspector.send");

#[derive(Clone, Debug, Default)]
pub struct InspectorHits {
    pub tab_rects: [Rect; 2],
    pub swatch_rect: Rect,
    pub device_rows: Vec<(u64, Rect)>,
    pub send_knobs: Vec<(u64, Rect)>,
    pub add_device: Rect,
    pub add_send: Rect,
}

pub fn layout_inspector(rect: Rect, vm: &StudioViewModel) -> InspectorHits {
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);
    let tab_bar = Rect::new(rect.x + pad, rect.y + 8.0, 124.0, 24.0);
    let tw = (tab_bar.width - 4.0) * 0.5;
    let tab_rects = [
        Rect::new(tab_bar.x + 2.0, tab_bar.y + 2.0, tw, 20.0),
        Rect::new(tab_bar.x + 2.0 + tw, tab_bar.y + 2.0, tw, 20.0),
    ];

    let card_y = tab_bar.bottom() + 10.0;
    let card_r = Rect::new(rect.x + pad, card_y, inner_w, 50.0);
    let swatch_rect = Rect::new(card_r.right() - 32.0, card_r.center().y - 11.0, 22.0, 22.0);

    // Estimate vertical y for devices and sends matching paint_inspector
    let mut y = card_r.bottom() + 10.0;
    if vm.view_mode == ViewMode::Edit {
        y += 18.0 + 36.0 * 2.0 + 10.0; // Note section
    }
    // Clip section (header + 2 rows of 3 + 1 row of 2)
    y += 18.0 + 36.0 * 2.0 + 38.0 + 10.0;
    // Track I/O
    y += 18.0 + 36.0 + 12.0;

    let mut device_rows = Vec::new();
    y += 18.0; // Devices header
    let dev_count = if vm.view_mode == ViewMode::Comp {
        3
    } else {
        vm.devices.len()
    };
    for i in 0..dev_count {
        let row = Rect::new(rect.x + pad, y, inner_w, 26.0);
        if let Some(d) = vm.devices.get(i) {
            device_rows.push((d.id, row));
        }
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

    InspectorHits {
        tab_rects,
        swatch_rect,
        device_rows,
        send_knobs,
        add_device,
        add_send,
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
            .slop(4.0),
        );
    }
    hits.add(
        HitRegion::new(ID_ADD_SEND, layout.add_send, Sense::CLICK | Sense::FOCUS)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Pointer),
    );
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
    let (clip_title, clip_sub) = if vm.view_mode == ViewMode::Comp {
        ("Guitar comp", "音频 · Guitar · 5 条")
    } else if let Some(c) = vm.selected_clip() {
        (c.title.as_str(), "MIDI 片段 · Keys · 40 个音符")
    } else {
        ("Chorus chords", "MIDI 片段 · Keys · 40 个音符")
    };
    let serif = type_scale::DISPLAY_SERIF_13.with_size(15.5);
    ctx.text.draw_label(
        clip_title,
        &serif,
        Rect::new(card_r.x + 16.0, card_r.y + 6.0, card_r.width - 56.0, 20.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        clip_sub,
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

    // In Edit mode: Note MPE parameter grid (`02_edit_meadow.png`)
    if vm.view_mode == ViewMode::Edit {
        draw_section_header(ctx, rect.x + pad, y, inner_w, "音符", Some("已选 4"));
        y += 18.0;
        draw_3col_fields(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("Velocity", "89–102"),
                ("Release", "64"),
                ("Chance", "100%"),
            ],
        );
        y += 36.0;
        draw_3col_fields(
            ctx,
            rect.x + pad,
            y,
            inner_w,
            [
                ("Pitch", "+0.0 半音"),
                ("Pressure", "71%"),
                ("Slide", "40%"),
            ],
        );
        y += 46.0;
    }

    // Clip parameter grid (`片段` / `音频片段`)
    let clip_hdr = if vm.view_mode == ViewMode::Comp {
        "音频片段"
    } else {
        "片段"
    };
    draw_section_header(ctx, rect.x + pad, y, inner_w, clip_hdr, None);
    y += 18.0;
    let start_str = if vm.view_mode == ViewMode::Comp {
        "17.1.1"
    } else {
        "25.1.1"
    };
    draw_3col_fields(
        ctx,
        rect.x + pad,
        y,
        inner_w,
        [("起点", start_str), ("长度", "8.0.0"), ("偏移", "0.0.0")],
    );
    y += 36.0;
    draw_3col_fields(
        ctx,
        rect.x + pad,
        y,
        inner_w,
        [("循环", "• 4.0.0"), ("增益", "0.0 dB"), ("移调", "0 半音")],
    );
    y += 36.0;

    // Quantize & Swing (or Elastic & Pitch in Comp)
    let half = (inner_w - 6.0) * 0.5;
    let (l1, v1, l2, v2) = if vm.view_mode == ViewMode::Comp {
        ("伸缩", "Elastic · Mono", "Pitch", "0 ct")
    } else {
        ("量化", "1/16 · 80%", "摇摆", "54%")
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
        v1,
        WidgetState::NORMAL,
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
        v2,
        None,
        TextAlign::Start,
        WidgetState::NORMAL,
    );
    y += 46.0;

    // Track I/O
    let tr_name = if vm.view_mode == ViewMode::Comp {
        "轨道 · Guitar"
    } else {
        "轨道 · Keys"
    };
    draw_section_header(ctx, rect.x + pad, y, inner_w, tr_name, None);
    y += 18.0;
    let in_lbl = if vm.view_mode == ViewMode::Comp {
        "输入 3 · 单声道"
    } else {
        "全部 MIDI · 通道 1"
    };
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
        WidgetState::NORMAL,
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
        "Master",
        WidgetState::NORMAL,
    );
    y += 48.0;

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
