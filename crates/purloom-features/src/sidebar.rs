//! Right 260px Sidebar Sheet: top search input (`搜索设备、预设、采样`), `助手 | 浏览器 | 项目`
//! tabs (Assistant closed by default per D28), Browser categories, and contextual device list.

use purloom_gfx::{Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, RightTab, Sense, TextAlign,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_icon, draw_layout_edit_outline, draw_search_field, draw_segmented_control, draw_sheet,
    Icon, PaintCtx, SegmentItem, WidgetState,
};

use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel, TrackKindVm};

pub const ID_SEARCH: WidgetId = WidgetId::named("sidebar.search");
pub const ID_SEARCH_CLEAR: WidgetId = WidgetId::named("sidebar.search.clear");
pub const ID_TAB_ASSISTANT: WidgetId = WidgetId::named("sidebar.tab.assistant");
pub const ID_TAB_BROWSER: WidgetId = WidgetId::named("sidebar.tab.browser");
pub const ID_TAB_PROJECT: WidgetId = WidgetId::named("sidebar.tab.project");
pub const ID_CAT_BASE: WidgetId = WidgetId::named("sidebar.cat");
pub const ID_ITEM_BASE: WidgetId = WidgetId::named("sidebar.item");

#[derive(Clone, Debug, Default)]
pub struct SidebarHits {
    pub search_rect: Rect,
    pub search_clear: Option<Rect>,
    pub tab_rects: [Rect; 3],
    pub cat_rects: [Rect; 5],
    pub item_rects: Vec<(u64, Rect)>,
}

pub(crate) fn filtered_browser_items(vm: &StudioViewModel) -> Vec<&BrowserItemVm> {
    let q = vm.browser_query.trim().to_lowercase();
    if q.is_empty() {
        vm.browser_items.iter().collect()
    } else {
        vm.browser_items
            .iter()
            .filter(|item| {
                item.name.to_lowercase().contains(&q)
                    || item.subtitle.to_lowercase().contains(&q)
                    || item.section.to_lowercase().contains(&q)
            })
            .collect()
    }
}

pub fn layout_sidebar(rect: Rect, vm: &StudioViewModel) -> SidebarHits {
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);
    let search_rect = Rect::new(rect.x + pad, rect.y + 10.0, inner_w, 28.0);
    let search_clear = (!vm.browser_query.is_empty()).then(|| {
        Rect::new(
            search_rect.right() - 8.0 - 14.0,
            search_rect.center().y - 7.0,
            14.0,
            14.0,
        )
    });

    let tab_r = Rect::new(rect.x + pad, search_rect.bottom() + 10.0, inner_w, 24.0);
    let tw = (tab_r.width - 4.0) / 3.0;
    let tab_rects = [
        Rect::new(tab_r.x + 2.0, tab_r.y + 2.0, tw, 20.0),
        Rect::new(tab_r.x + 2.0 + tw, tab_r.y + 2.0, tw, 20.0),
        Rect::new(tab_r.x + 2.0 + tw * 2.0, tab_r.y + 2.0, tw, 20.0),
    ];

    let cat_y = tab_r.bottom() + 10.0;
    let cw = inner_w / 5.0;
    let cat_rects = [
        Rect::new(rect.x + pad, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw * 2.0, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw * 3.0, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw * 4.0, cat_y, cw, 22.0),
    ];

    let mut item_rects = Vec::new();
    let mut y = cat_y + 30.0;
    let mut last_section = "";
    for item in filtered_browser_items(vm) {
        if item.section != last_section {
            if !last_section.is_empty() {
                y += 8.0;
            }
            y += 20.0;
            last_section = &item.section;
        }
        let r = Rect::new(rect.x + pad, y, inner_w, 36.0);
        item_rects.push((item.id, r));
        y += 38.0;
    }

    SidebarHits {
        search_rect,
        search_clear,
        tab_rects,
        cat_rects,
        item_rects,
    }
}

pub fn register_sidebar_hits(layout: &SidebarHits, ws: &Workspace, hits: &mut HitStack) {
    hits.add(
        HitRegion::new(ID_SEARCH, layout.search_rect, Sense::CLICK | Sense::FOCUS)
            .layer(ZLayer::Base)
            .cursor(CursorIcon::Text),
    );
    if let Some(cr) = layout.search_clear {
        hits.add(
            HitRegion::new(ID_SEARCH_CLEAR, cr, Sense::CLICK)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .slop(3.0),
        );
    }
    for (id, r) in [
        (ID_TAB_ASSISTANT, layout.tab_rects[0]),
        (ID_TAB_BROWSER, layout.tab_rects[1]),
        (ID_TAB_PROJECT, layout.tab_rects[2]),
    ] {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }
    if ws.right_tab == RightTab::Browser {
        for (i, &r) in layout.cat_rects.iter().enumerate() {
            hits.add(
                HitRegion::new(ID_CAT_BASE.child(i as u64), r, Sense::CLICK)
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
            );
        }
        for &(id, r) in &layout.item_rects {
            hits.add(
                HitRegion::new(
                    ID_ITEM_BASE.child(id),
                    r,
                    Sense::CLICK | Sense::DRAG | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
        }
    }
}

pub fn paint_sidebar(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &SidebarHits,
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

    // Search bar
    let _ = draw_search_field(
        ctx,
        layout.search_rect,
        &vm.browser_query,
        "搜索设备、预设、采样",
        WidgetState::from_input(ID_SEARCH, input),
    );

    // Tabs: 助手 | 浏览器 | 项目 (Browser active by default, Assistant closed per D28)
    let tab_bar = Rect::new(
        layout.search_rect.x,
        layout.search_rect.bottom() + 10.0,
        layout.search_rect.width,
        24.0,
    );
    let active_idx = match ws.right_tab {
        RightTab::Assistant => 0,
        RightTab::Browser => 1,
        RightTab::Project => 2,
    };
    let hovered = [ID_TAB_ASSISTANT, ID_TAB_BROWSER, ID_TAB_PROJECT]
        .iter()
        .position(|&id| input.hovered() == Some(id));
    let pressed = [ID_TAB_ASSISTANT, ID_TAB_BROWSER, ID_TAB_PROJECT]
        .iter()
        .position(|&id| input.is_pressed(id));
    let _ = draw_segmented_control(
        ctx,
        tab_bar,
        &[
            SegmentItem::text("助手"),
            SegmentItem::text("浏览器"),
            SegmentItem::text("项目"),
        ],
        active_idx,
        hovered,
        pressed,
        false,
    );

    match ws.right_tab {
        RightTab::Browser => paint_browser(ctx, rect, layout, vm, input),
        RightTab::Assistant => paint_assistant_placeholder(ctx, rect, tab_bar.bottom() + 14.0),
        RightTab::Project => paint_project_tab(ctx, rect, tab_bar.bottom() + 14.0, vm),
    }

    ctx.cmds.push(Command::PopClip);
}

fn paint_browser(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    layout: &SidebarHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let cats = [
        (BrowserCategory::Devices, "设备"),
        (BrowserCategory::Presets, "预设"),
        (BrowserCategory::Samples, "采样"),
        (BrowserCategory::Clips, "片段"),
        (BrowserCategory::Files, "文件"),
    ];
    for (i, &(cat, label)) in cats.iter().enumerate() {
        let cr = layout.cat_rects[i];
        let active = vm.browser_category == cat;
        if active {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(cr.x + 6.0, cr.bottom() - 2.0, cr.width - 12.0, 1.75),
                radius: 1.0,
                color: pal.ink,
            });
        }
        ctx.text.draw_label(
            label,
            if active {
                &type_scale::LABEL_12
            } else {
                &type_scale::BODY_12
            },
            cr,
            TextAlign::Center,
            if active { pal.ink } else { pal.muted },
            ctx.cmds,
        );
    }

    // Subtle hairline under category tabs
    let line_y = layout.cat_rects[0].bottom() + 1.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x + 10.0, line_y),
        to: Point::new(rect.right() - 10.0, line_y),
        width: 1.0,
        color: pal.line,
    });

    let items = filtered_browser_items(vm);
    let mut last_sec = "";
    for (idx, item) in items.iter().enumerate() {
        let Some(&(_, row)) = layout.item_rects.get(idx) else {
            break;
        };
        if row.y > rect.bottom() {
            break;
        }
        if item.section != last_sec {
            ctx.text.draw_label(
                &item.section,
                &type_scale::CAPTION_10,
                Rect::new(row.x, row.y - 18.0, row.width, 16.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            last_sec = &item.section;
        }
        let wid = ID_ITEM_BASE.child(item.id);
        let hovered = input.hovered() == Some(wid);
        let selected = item.selected;
        let (bg, fg, sub_fg) = if selected {
            (pal.select, pal.on_primary, pal.on_primary.with_alpha(0.90))
        } else if hovered {
            (pal.sheet_2, pal.ink, pal.muted)
        } else {
            (purloom_gfx::Color::TRANSPARENT, pal.ink, pal.muted)
        };
        if bg.a > 0.001 {
            ctx.cmds.push(Command::RoundedRect {
                rect: row,
                radii: [radius::CONTROL; 4],
                fill: bg,
                border_width: 0.0,
                border_color: purloom_gfx::Color::TRANSPARENT,
            });
        }
        let icon = match item.icon_kind {
            0 => Icon::Synth,
            1 => Icon::Filter,
            _ => Icon::Reverb,
        };
        draw_icon(
            icon,
            Rect::new(row.x + 6.0, row.y + 8.0, 14.0, 14.0),
            if selected { pal.on_primary } else { pal.muted },
            ctx.cmds,
        );
        ctx.text.draw_label(
            &item.name,
            &type_scale::LABEL_12,
            Rect::new(row.x + 26.0, row.y + 3.0, row.width - 32.0, 16.0),
            TextAlign::Start,
            fg,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &item.subtitle,
            &type_scale::CAPTION_10,
            Rect::new(row.x + 26.0, row.y + 19.0, row.width - 32.0, 14.0),
            TextAlign::Start,
            sub_fg,
            ctx.cmds,
        );
    }
}

fn paint_assistant_placeholder(ctx: &mut PaintCtx<'_>, rect: Rect, y: f32) {
    let pal = ctx.palette;
    let card = Rect::new(rect.x + 10.0, y, rect.width - 20.0, 88.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: card,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    ctx.text.draw_label(
        "Loom 助手（按需展开）",
        &type_scale::LABEL_12,
        Rect::new(card.x + 10.0, card.y + 10.0, card.width - 20.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "可对当前选区提出编曲与混音建议",
        &type_scale::SMALL_10_5,
        Rect::new(card.x + 10.0, card.y + 34.0, card.width - 20.0, 18.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "所有改动均需人工确认后原子提交",
        &type_scale::CAPTION_10,
        Rect::new(card.x + 10.0, card.y + 56.0, card.width - 20.0, 16.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
}

fn paint_project_tab(ctx: &mut PaintCtx<'_>, rect: Rect, y: f32, vm: &StudioViewModel) {
    let pal = ctx.palette;
    let status_str = if !vm.save_status.is_empty() {
        vm.save_status.clone()
    } else if vm.is_dirty {
        "未保存".to_owned()
    } else {
        "已保存".to_owned()
    };
    let tempo_str = format!("{:.2} BPM · {}/{}", vm.bpm, vm.meter_num, vm.meter_den);
    let key_str = if vm.key_signature.is_empty() {
        "未设定"
    } else {
        vm.key_signature.as_str()
    };
    let non_master = vm
        .tracks
        .iter()
        .filter(|t| t.kind != TrackKindVm::Master)
        .count();
    let has_master = vm.tracks.iter().any(|t| t.kind == TrackKindVm::Master);
    let tracks_str = if has_master {
        format!("{non_master} 条轨道 + Master")
    } else {
        format!("{non_master} 条轨道")
    };
    let rows = [
        ("工程名称", vm.project_title.as_str()),
        ("状态", status_str.as_str()),
        ("曲速", tempo_str.as_str()),
        ("调性", key_str),
        ("轨道数量", tracks_str.as_str()),
    ];
    let mut cy = y;
    for (k, v) in rows {
        let r = Rect::new(rect.x + 10.0, cy, rect.width - 20.0, 26.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: r,
            radii: [radius::CONTROL; 4],
            fill: pal.sheet_2,
            border_width: 1.0,
            border_color: pal.line,
        });
        ctx.text.draw_label(
            k,
            &type_scale::CAPTION_10,
            Rect::new(r.x + 8.0, r.y, r.width * 0.42, r.height),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        ctx.text.draw_label(
            v,
            &type_scale::LABEL_12,
            Rect::new(r.x + r.width * 0.42, r.y, r.width * 0.54, r.height),
            TextAlign::End,
            pal.ink,
            ctx.cmds,
        );
        cy += 30.0;
    }
}
