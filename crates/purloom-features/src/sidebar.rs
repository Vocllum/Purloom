//! Right 260–292px Sidebar Sheet: top search input (`搜索设备、预设、采样`), `助手 | 浏览器 | 项目`
//! tabs (Assistant closed by default per D28), grouped & scrollable Browser with drag-ready rows
//! and audition indicators, interactive Loom Assistant tab, and real Project overview/export tab.

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, CursorIcon, HitRegion, HitStack, InputState, RightTab, Sense, TextAlign,
    WidgetId, Workspace, ZLayer,
};
use purloom_widgets::{
    draw_icon, draw_layout_edit_outline, draw_pill_button, draw_search_field,
    draw_segmented_control, draw_sheet, draw_well, Icon, PaintCtx, PillVariant, SegmentItem,
    WidgetState,
};

use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel, TrackKindVm};

pub const ID_SEARCH: WidgetId = WidgetId::named("sidebar.search");
pub const ID_SEARCH_CLEAR: WidgetId = WidgetId::named("sidebar.search.clear");
pub const ID_TAB_ASSISTANT: WidgetId = WidgetId::named("sidebar.tab.assistant");
pub const ID_TAB_BROWSER: WidgetId = WidgetId::named("sidebar.tab.browser");
pub const ID_TAB_PROJECT: WidgetId = WidgetId::named("sidebar.tab.project");
pub const ID_CAT_BASE: WidgetId = WidgetId::named("sidebar.cat");
pub const ID_SUBCAT_ALL: WidgetId = WidgetId::named("sidebar.subcat.all");
pub const ID_SUBCAT_INSTRUMENTS: WidgetId = WidgetId::named("sidebar.subcat.instruments");
pub const ID_SUBCAT_EFFECTS: WidgetId = WidgetId::named("sidebar.subcat.effects");
pub const ID_BROWSER_LIST: WidgetId = WidgetId::named("sidebar.browser.list");
pub const ID_ITEM_BASE: WidgetId = WidgetId::named("sidebar.item");
pub const ID_ITEM_AUDITION_BASE: WidgetId = WidgetId::named("sidebar.item.audition");

pub const ID_ASSISTANT_INPUT: WidgetId = WidgetId::named("sidebar.assistant.input");
pub const ID_ASSISTANT_SEND: WidgetId = WidgetId::named("sidebar.assistant.send");
pub const ID_ASSISTANT_ACTION_BASE: WidgetId = WidgetId::named("sidebar.assistant.action");
pub const ID_ASSISTANT_APPLY: WidgetId = WidgetId::named("sidebar.assistant.apply");
pub const ID_ASSISTANT_DISMISS: WidgetId = WidgetId::named("sidebar.assistant.dismiss");

pub const ID_PROJ_SAVE: WidgetId = WidgetId::named("sidebar.project.save");
pub const ID_PROJ_TRACK_BASE: WidgetId = WidgetId::named("sidebar.project.track");
pub const ID_PROJ_DEVICE_BASE: WidgetId = WidgetId::named("sidebar.project.device");
pub const ID_PROJ_DEVICE_BYPASS_BASE: WidgetId = WidgetId::named("sidebar.project.device.bypass");
pub const ID_PROJ_EXPORT_WAV: WidgetId = WidgetId::named("sidebar.project.export.wav");
pub const ID_PROJ_EXPORT_MIDI: WidgetId = WidgetId::named("sidebar.project.export.midi");
pub const ID_PROJ_EXPORT_DAWPROJECT: WidgetId =
    WidgetId::named("sidebar.project.export.dawproject");

/// Quick-action prompt presets shown in the interactive Loom Assistant tab: `(button_label, prompt)`.
pub const ASSISTANT_QUICK_PROMPTS: &[(&str, &str)] = &[
    ("量化与律动", "对当前选中轨道执行量化并匹配工程律动"),
    (
        "响度与平衡",
        "分析当前主总线响度与各轨电平，提出混音平衡建议",
    ),
    ("推荐效果链", "为当前轨道推荐并建议添加匹配的效果器链"),
    ("整理与并轨", "检查当前编排选区并准备整合或并轨提案"),
];

const ROW_H: f32 = 36.0;
const ROW_STEP: f32 = 38.0;
const SECTION_H: f32 = 22.0;
const SECTION_GAP: f32 = 8.0;

#[derive(Clone, Debug, Default)]
pub struct SidebarHits {
    pub search_rect: Rect,
    pub search_clear: Option<Rect>,
    pub tab_rects: [Rect; 3],
    pub cat_rects: [Rect; 5],
    pub subcat_rects: Option<[Rect; 3]>,
    pub list_viewport: Rect,
    pub list_content_h: f32,
    pub max_scroll_y: f32,
    pub section_headers: Vec<(String, usize, Rect)>,
    pub item_rects: Vec<(u64, Rect)>,
    pub audition_rects: Vec<(u64, Rect)>,
    pub assistant_input: Rect,
    pub assistant_send: Rect,
    pub assistant_actions: [Rect; 4],
    pub assistant_apply: Rect,
    pub assistant_dismiss: Rect,
    pub project_save: Rect,
    pub project_tracks_viewport: Rect,
    pub project_tracks: Vec<(u64, Rect)>,
    pub project_devices_viewport: Rect,
    pub project_devices: Vec<(u64, Rect)>,
    pub project_device_bypasses: Vec<(u64, Rect)>,
    pub project_export_wav: Rect,
    pub project_export_midi: Rect,
    pub project_export_dawproject: Rect,
}

/// Returns the canonical Browser group tag (`Instruments`, `Effects`, `Presets`, `Samples`,
/// `Clips`, `Files`) for `item` under `active_cat`.
pub fn browser_group_tag(item: &BrowserItemVm, active_cat: BrowserCategory) -> &'static str {
    match item.category {
        BrowserCategory::Instruments => "Instruments",
        BrowserCategory::Effects => "Effects",
        BrowserCategory::Presets => "Presets",
        BrowserCategory::Samples => "Samples",
        BrowserCategory::Clips => "Clips",
        BrowserCategory::Files => "Files",
        BrowserCategory::Devices => match active_cat {
            BrowserCategory::Presets => "Presets",
            BrowserCategory::Samples => "Samples",
            BrowserCategory::Clips => "Clips",
            BrowserCategory::Files => "Files",
            BrowserCategory::Instruments => "Instruments",
            BrowserCategory::Effects => "Effects",
            BrowserCategory::Devices => {
                if item.icon_kind == 0 {
                    "Instruments"
                } else {
                    "Effects"
                }
            }
        },
    }
}

/// Formats a grouped Browser section header label combining canonical group tags
/// (`Instruments`/`Effects`/`Presets`/`Samples`/`Files`) with any sub-section caption.
pub fn browser_section_header(item: &BrowserItemVm, active_cat: BrowserCategory) -> String {
    let group = browser_group_tag(item, active_cat);
    let raw = item.section.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case(group) {
        group.to_owned()
    } else if raw.starts_with(group) {
        raw.to_owned()
    } else {
        format!("{group} · {raw}")
    }
}

/// True when `item` supports direct CueBus / sample / preset audition from the Browser row.
pub fn is_auditionable_item(item: &BrowserItemVm, active_cat: BrowserCategory) -> bool {
    matches!(
        item.category,
        BrowserCategory::Samples
            | BrowserCategory::Presets
            | BrowserCategory::Clips
            | BrowserCategory::Files
    ) || matches!(
        active_cat,
        BrowserCategory::Samples
            | BrowserCategory::Presets
            | BrowserCategory::Clips
            | BrowserCategory::Files
    ) || item.entry_key.starts_with("asset:")
        || item.entry_key.starts_with("preset:")
        || item.entry_key.starts_with("sample:")
}

/// Returns filtered Browser items grouped contiguously by section header in first-seen order.
pub(crate) fn filtered_browser_items(vm: &StudioViewModel) -> Vec<&BrowserItemVm> {
    let q = vm.browser_query.trim().to_lowercase();
    let mut matched: Vec<&BrowserItemVm> = vm
        .browser_items
        .iter()
        .filter(|item| {
            if q.is_empty() {
                true
            } else {
                let sec = browser_section_header(item, vm.browser_category).to_lowercase();
                item.name.to_lowercase().contains(&q)
                    || item.subtitle.to_lowercase().contains(&q)
                    || item.section.to_lowercase().contains(&q)
                    || sec.contains(&q)
            }
        })
        .collect();

    if matches!(
        vm.browser_category,
        BrowserCategory::Instruments | BrowserCategory::Effects
    ) {
        let want_inst = vm.browser_category == BrowserCategory::Instruments;
        let sub_filtered: Vec<&BrowserItemVm> = matched
            .iter()
            .copied()
            .filter(|item| {
                let is_inst = item.category == BrowserCategory::Instruments
                    || (item.category == BrowserCategory::Devices && item.icon_kind == 0);
                is_inst == want_inst
            })
            .collect();
        if !sub_filtered.is_empty() {
            matched = sub_filtered;
        }
    }

    // Group contiguously by resolved section header in first-seen order so headers never repeat.
    let mut section_order: Vec<String> = Vec::new();
    for item in &matched {
        let key = browser_section_header(item, vm.browser_category);
        if !section_order.iter().any(|s| s == &key) {
            section_order.push(key);
        }
    }
    let mut grouped = Vec::with_capacity(matched.len());
    for sec in &section_order {
        for item in &matched {
            if browser_section_header(item, vm.browser_category) == *sec {
                grouped.push(*item);
            }
        }
    }
    grouped
}

/// Clamps a vertical scroll offset against the Browser list's scrollable extent.
pub fn clamp_browser_scroll(layout: &SidebarHits, scroll_y: f32) -> f32 {
    if !scroll_y.is_finite() {
        return 0.0;
    }
    scroll_y.clamp(0.0, layout.max_scroll_y.max(0.0))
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

    // Browser category bar (exact 5-slot mapping: Devices, Presets, Samples, Clips, Files)
    let cat_y = tab_r.bottom() + 10.0;
    let cw = inner_w / 5.0;
    let cat_rects = [
        Rect::new(rect.x + pad, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw * 2.0, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw * 3.0, cat_y, cw, 22.0),
        Rect::new(rect.x + pad + cw * 4.0, cat_y, cw, 22.0),
    ];

    let show_subcats = matches!(
        vm.browser_category,
        BrowserCategory::Devices | BrowserCategory::Instruments | BrowserCategory::Effects
    );
    let subcat_rects = show_subcats.then(|| {
        let sy = cat_y + 27.0;
        let gap = 4.0;
        let sw = ((inner_w - gap * 2.0) / 3.0).max(24.0);
        [
            Rect::new(rect.x + pad, sy, sw, 20.0),
            Rect::new(rect.x + pad + sw + gap, sy, sw, 20.0),
            Rect::new(rect.x + pad + (sw + gap) * 2.0, sy, sw, 20.0),
        ]
    });

    let list_top = if show_subcats {
        cat_y + 53.0
    } else {
        cat_y + 29.0
    };
    let list_viewport = Rect::new(
        rect.x + pad,
        list_top,
        inner_w,
        (rect.bottom() - list_top - 8.0).max(40.0),
    );

    // Measure unclipped Browser content height first so scroll_y clamps accurately.
    let items = filtered_browser_items(vm);
    let mut sections: Vec<(String, usize)> = Vec::new();
    for item in &items {
        let sec = browser_section_header(item, vm.browser_category);
        if let Some(last) = sections.last_mut().filter(|(s, _)| s == &sec) {
            last.1 += 1;
        } else {
            sections.push((sec, 1));
        }
    }
    let mut content_h = 0.0_f32;
    for (idx, &(_, count)) in sections.iter().enumerate() {
        if idx > 0 {
            content_h += SECTION_GAP;
        }
        content_h += SECTION_H + count as f32 * ROW_STEP;
    }
    let max_scroll_y = (content_h - list_viewport.height).max(0.0);
    let scroll_y = if vm.browser_scroll_y.is_finite() {
        vm.browser_scroll_y.clamp(0.0, max_scroll_y)
    } else {
        0.0
    };

    let scrollbar_inset = if max_scroll_y > 1.0 { 7.0 } else { 0.0 };
    let row_w = (inner_w - scrollbar_inset).max(0.0);
    let mut section_headers = Vec::with_capacity(sections.len());
    let mut item_rects = Vec::with_capacity(items.len());
    let mut audition_rects = Vec::new();
    let mut y = list_viewport.y - scroll_y;
    let mut cursor_item = 0_usize;
    for (s_idx, (sec_label, count)) in sections.into_iter().enumerate() {
        if s_idx > 0 {
            y += SECTION_GAP;
        }
        section_headers.push((
            sec_label,
            count,
            Rect::new(rect.x + pad, y, row_w, SECTION_H),
        ));
        y += SECTION_H;
        for _ in 0..count {
            let item = items[cursor_item];
            cursor_item += 1;
            let row = Rect::new(rect.x + pad, y, row_w, ROW_H);
            item_rects.push((item.id, row));
            if is_auditionable_item(item, vm.browser_category) && row.width >= 60.0 {
                audition_rects.push((
                    item.id,
                    Rect::new(row.right() - 24.0, row.center().y - 10.0, 20.0, 20.0),
                ));
            }
            y += ROW_STEP;
        }
    }

    // Assistant tab geometry
    let content_y = tab_r.bottom() + 10.0;
    let status_h = 66.0;
    let prompt_y = content_y + status_h + 8.0;
    let send_w = 48.0_f32.min((inner_w * 0.25).max(36.0));
    let assistant_input = Rect::new(
        rect.x + pad,
        prompt_y,
        (inner_w - send_w - 6.0).max(40.0),
        28.0,
    );
    let assistant_send = Rect::new(assistant_input.right() + 6.0, prompt_y, send_w, 28.0);
    let qa_top = prompt_y + 28.0 + 24.0;
    let qa_gap = 6.0;
    let qa_w = ((inner_w - qa_gap) * 0.5).max(40.0);
    let assistant_actions = [
        Rect::new(rect.x + pad, qa_top, qa_w, 26.0),
        Rect::new(rect.x + pad + qa_w + qa_gap, qa_top, qa_w, 26.0),
        Rect::new(rect.x + pad, qa_top + 32.0, qa_w, 26.0),
        Rect::new(rect.x + pad + qa_w + qa_gap, qa_top + 32.0, qa_w, 26.0),
    ];
    let prop_top = qa_top + 66.0;
    let prop_h = (rect.bottom() - prop_top - 10.0).max(96.0);
    let prop_btn_y = prop_top + prop_h - 34.0;
    let prop_btn_w = ((inner_w - 20.0 - 6.0) * 0.5).max(40.0);
    let assistant_apply = Rect::new(rect.x + pad + 10.0, prop_btn_y, prop_btn_w, 24.0);
    let assistant_dismiss = Rect::new(assistant_apply.right() + 6.0, prop_btn_y, prop_btn_w, 24.0);

    // Project tab geometry
    let meta_h = 74.0;
    let project_save = Rect::new(rect.right() - pad - 60.0, content_y + 8.0, 52.0, 22.0);
    let export_h = 76.0;
    let export_top = (rect.bottom() - export_h - 10.0).max(content_y + meta_h + 64.0);
    let mid_top = content_y + meta_h + 10.0;
    let mid_h = (export_top - mid_top - 8.0).max(80.0);
    let tracks_sec_h = (mid_h * 0.56).max(40.0);
    let project_tracks_viewport = Rect::new(
        rect.x + pad,
        mid_top + 18.0,
        inner_w,
        (tracks_sec_h - 22.0).max(24.0),
    );
    let mut project_tracks = Vec::with_capacity(vm.tracks.len());
    let mut ty = project_tracks_viewport.y;
    for tr in &vm.tracks {
        let r = Rect::new(rect.x + pad, ty, inner_w, 24.0);
        if r.bottom() > project_tracks_viewport.bottom() + 2.0 {
            break;
        }
        project_tracks.push((tr.id, r));
        ty += 26.0;
    }

    let dev_sec_top = mid_top + tracks_sec_h + 4.0;
    let project_devices_viewport = Rect::new(
        rect.x + pad,
        dev_sec_top + 18.0,
        inner_w,
        (export_top - (dev_sec_top + 18.0) - 8.0).max(24.0),
    );
    let mut project_devices = Vec::with_capacity(vm.devices.len());
    let mut project_device_bypasses = Vec::with_capacity(vm.devices.len());
    let mut dy = project_devices_viewport.y;
    for dev in &vm.devices {
        let r = Rect::new(rect.x + pad, dy, inner_w, 24.0);
        if r.bottom() > project_devices_viewport.bottom() + 2.0 {
            break;
        }
        let bypass_r = Rect::new(r.x + 4.0, r.center().y - 8.0, 16.0, 16.0);
        project_devices.push((dev.id, r));
        project_device_bypasses.push((dev.id, bypass_r));
        dy += 26.0;
    }

    let exp_y1 = export_top + 18.0;
    let exp_y2 = exp_y1 + 28.0;
    let exp_half = ((inner_w - 6.0) * 0.5).max(40.0);
    let project_export_wav = Rect::new(rect.x + pad, exp_y1, inner_w, 24.0);
    let project_export_midi = Rect::new(rect.x + pad, exp_y2, exp_half, 24.0);
    let project_export_dawproject =
        Rect::new(project_export_midi.right() + 6.0, exp_y2, exp_half, 24.0);

    SidebarHits {
        search_rect,
        search_clear,
        tab_rects,
        cat_rects,
        subcat_rects,
        list_viewport,
        list_content_h: content_h,
        max_scroll_y,
        section_headers,
        item_rects,
        audition_rects,
        assistant_input,
        assistant_send,
        assistant_actions,
        assistant_apply,
        assistant_dismiss,
        project_save,
        project_tracks_viewport,
        project_tracks,
        project_devices_viewport,
        project_devices,
        project_device_bypasses,
        project_export_wav,
        project_export_midi,
        project_export_dawproject,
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
            HitRegion::new(ID_SEARCH_CLEAR, cr, Sense::CLICK | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer)
                .auto_slop(),
        );
    }
    for (id, r) in [
        (ID_TAB_ASSISTANT, layout.tab_rects[0]),
        (ID_TAB_BROWSER, layout.tab_rects[1]),
        (ID_TAB_PROJECT, layout.tab_rects[2]),
    ] {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::HOVER | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }

    match ws.right_tab {
        RightTab::Browser => {
            for (i, &r) in layout.cat_rects.iter().enumerate() {
                hits.add(
                    HitRegion::new(
                        ID_CAT_BASE.child(i as u64),
                        r,
                        Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
            }
            if let Some(subs) = layout.subcat_rects {
                for (id, r) in [
                    (ID_SUBCAT_ALL, subs[0]),
                    (ID_SUBCAT_INSTRUMENTS, subs[1]),
                    (ID_SUBCAT_EFFECTS, subs[2]),
                ] {
                    hits.add(
                        HitRegion::new(id, r, Sense::CLICK | Sense::HOVER)
                            .layer(ZLayer::Base)
                            .cursor(CursorIcon::Pointer),
                    );
                }
            }
            // Scroll viewport underneath rows: wheel events anywhere in the list resolve here.
            hits.add(
                HitRegion::new(ID_BROWSER_LIST, layout.list_viewport, Sense::SCROLL)
                    .layer(ZLayer::Base),
            );
            hits.push_clip(layout.list_viewport);
            for &(id, r) in &layout.item_rects {
                hits.add(
                    HitRegion::new(
                        ID_ITEM_BASE.child(id),
                        r,
                        Sense::DRAG | Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Grab),
                );
            }
            for &(id, ar) in &layout.audition_rects {
                hits.add(
                    HitRegion::new(
                        ID_ITEM_AUDITION_BASE.child(id),
                        ar,
                        Sense::CLICK | Sense::HOVER,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
                );
            }
            hits.pop_clip();
        }
        RightTab::Assistant => {
            hits.add(
                HitRegion::new(
                    ID_ASSISTANT_INPUT,
                    layout.assistant_input,
                    Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Text),
            );
            hits.add(
                HitRegion::new(
                    ID_ASSISTANT_SEND,
                    layout.assistant_send,
                    Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
            for (i, &r) in layout.assistant_actions.iter().enumerate() {
                hits.add(
                    HitRegion::new(
                        ID_ASSISTANT_ACTION_BASE.child(i as u64),
                        r,
                        Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
            }
            hits.add(
                HitRegion::new(
                    ID_ASSISTANT_APPLY,
                    layout.assistant_apply,
                    Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
            hits.add(
                HitRegion::new(
                    ID_ASSISTANT_DISMISS,
                    layout.assistant_dismiss,
                    Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
        }
        RightTab::Project => {
            hits.add(
                HitRegion::new(
                    ID_PROJ_SAVE,
                    layout.project_save,
                    Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                )
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
            );
            hits.push_clip(layout.project_tracks_viewport);
            for &(tid, r) in &layout.project_tracks {
                hits.add(
                    HitRegion::new(
                        ID_PROJ_TRACK_BASE.child(tid),
                        r,
                        Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
            }
            hits.pop_clip();

            hits.push_clip(layout.project_devices_viewport);
            for &(did, r) in &layout.project_devices {
                hits.add(
                    HitRegion::new(
                        ID_PROJ_DEVICE_BASE.child(did),
                        r,
                        Sense::CLICK | Sense::HOVER | Sense::FOCUS,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer),
                );
            }
            for &(did, br) in &layout.project_device_bypasses {
                hits.add(
                    HitRegion::new(
                        ID_PROJ_DEVICE_BYPASS_BASE.child(did),
                        br,
                        Sense::CLICK | Sense::HOVER,
                    )
                    .layer(ZLayer::Base)
                    .cursor(CursorIcon::Pointer)
                    .auto_slop(),
                );
            }
            hits.pop_clip();

            for (id, r) in [
                (ID_PROJ_EXPORT_WAV, layout.project_export_wav),
                (ID_PROJ_EXPORT_MIDI, layout.project_export_midi),
                (ID_PROJ_EXPORT_DAWPROJECT, layout.project_export_dawproject),
            ] {
                hits.add(
                    HitRegion::new(id, r, Sense::CLICK | Sense::HOVER | Sense::FOCUS)
                        .layer(ZLayer::Base)
                        .cursor(CursorIcon::Pointer),
                );
            }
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
    draw_sheet(rect, radius::SHEET, None, ctx.palette, ctx.craft, ctx.cmds);
    if ws.layout_edit_mode {
        draw_layout_edit_outline(
            rect.inflate(-3.0),
            radius::SHEET - 2.0,
            ctx.palette,
            ctx.cmds,
        );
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
        RightTab::Assistant => {
            paint_assistant_tab(ctx, rect, tab_bar.bottom() + 10.0, layout, vm, input)
        }
        RightTab::Project => {
            paint_project_tab(ctx, rect, tab_bar.bottom() + 10.0, layout, vm, input)
        }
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
        let wid = ID_CAT_BASE.child(i as u64);
        let hovered = input.hovered() == Some(wid);
        let active = vm.browser_category == cat
            || (cat == BrowserCategory::Devices
                && matches!(
                    vm.browser_category,
                    BrowserCategory::Instruments | BrowserCategory::Effects
                ));
        if hovered && !active {
            ctx.cmds.push(Command::RoundedRect {
                rect: cr.inflate_xy(-2.0, -1.0),
                radii: [radius::CHIP; 4],
                fill: pal.sheet_2,
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            });
        }
        if active {
            ctx.cmds.push(Command::Rect {
                rect: Rect::new(cr.x + 5.0, cr.bottom() - 2.0, cr.width - 10.0, 2.0),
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
            if active || hovered {
                pal.ink
            } else {
                pal.muted
            },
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

    if let Some(subs) = layout.subcat_rects {
        for (id, r, lbl, active) in [
            (
                ID_SUBCAT_ALL,
                subs[0],
                "全部",
                vm.browser_category == BrowserCategory::Devices,
            ),
            (
                ID_SUBCAT_INSTRUMENTS,
                subs[1],
                "乐器",
                vm.browser_category == BrowserCategory::Instruments,
            ),
            (
                ID_SUBCAT_EFFECTS,
                subs[2],
                "效果",
                vm.browser_category == BrowserCategory::Effects,
            ),
        ] {
            draw_pill_button(
                ctx,
                r,
                Some(lbl),
                None,
                if active {
                    PillVariant::Tinted(pal.select)
                } else {
                    PillVariant::Ghost
                },
                WidgetState::from_input(id, input).active(active),
            );
        }
    }

    let vp = layout.list_viewport;
    ctx.cmds.push(Command::PushClip(vp));

    let items = filtered_browser_items(vm);
    if items.is_empty() {
        let empty_r = Rect::new(vp.x, vp.y + 8.0, vp.width, 64.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: empty_r,
            radii: [radius::CARD; 4],
            fill: pal.sheet_2.with_alpha(0.65),
            border_width: 1.0,
            border_color: pal.line,
        });
        let msg = if vm.browser_query.trim().is_empty() {
            "当前分类暂无可用条目"
        } else {
            "未找到匹配的设备、预设或采样"
        };
        ctx.text.draw_label(
            msg,
            &type_scale::SMALL_10_5,
            empty_r,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
        ctx.cmds.push(Command::PopClip);
        return;
    }

    // Grouped section headers
    for (sec_label, count, hdr_r) in &layout.section_headers {
        if hdr_r.bottom() < vp.y - 4.0 || hdr_r.y > vp.bottom() + 4.0 {
            continue;
        }
        ctx.cmds.push(Command::RoundedRect {
            rect: Rect::new(hdr_r.x, hdr_r.y + 2.0, hdr_r.width, hdr_r.height - 4.0),
            radii: [radius::CHIP; 4],
            fill: pal.sheet_2.with_alpha(0.55),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        ctx.text.draw_label(
            sec_label,
            &type_scale::CAPTION_10,
            Rect::new(
                hdr_r.x + 6.0,
                hdr_r.y,
                (hdr_r.width - 34.0).max(0.0),
                hdr_r.height,
            ),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        let cnt_str = format!("{count}");
        ctx.text.draw_label(
            &cnt_str,
            &type_scale::MONO_10_5,
            Rect::new(hdr_r.right() - 26.0, hdr_r.y, 20.0, hdr_r.height),
            TextAlign::End,
            pal.muted,
            ctx.cmds,
        );
    }

    // Drag-ready item rows with audition speaker/play indicator
    for (idx, item) in items.iter().enumerate() {
        let Some(&(_, row)) = layout.item_rects.get(idx) else {
            break;
        };
        if row.bottom() < vp.y - 4.0 {
            continue;
        }
        if row.y > vp.bottom() + 4.0 {
            break;
        }
        let wid = ID_ITEM_BASE.child(item.id);
        let aud_wid = ID_ITEM_AUDITION_BASE.child(item.id);
        let aud_hovered = input.hovered() == Some(aud_wid);
        let aud_pressed = input.is_pressed(aud_wid);
        let dragging = input.is_dragging(wid);
        let hovered = input.hovered() == Some(wid) || aud_hovered;
        let selected = item.selected;

        let (bg, fg, sub_fg, border) = if selected {
            (
                pal.select,
                pal.on_primary,
                pal.on_primary.with_alpha(0.88),
                if dragging {
                    pal.ink
                } else {
                    Color::TRANSPARENT
                },
            )
        } else if dragging {
            (pal.sheet_3, pal.ink, pal.sub, pal.select)
        } else if hovered {
            (pal.sheet_2, pal.ink, pal.muted, pal.line)
        } else {
            (Color::TRANSPARENT, pal.ink, pal.muted, Color::TRANSPARENT)
        };
        if bg.a > 0.001 || border.a > 0.001 {
            ctx.cmds.push(Command::RoundedRect {
                rect: row,
                radii: [radius::CONTROL; 4],
                fill: bg,
                border_width: if border.a > 0.001 { 1.0 } else { 0.0 },
                border_color: border,
            });
        }

        let icon = browser_item_icon(item, vm.browser_category);
        draw_icon(
            icon,
            Rect::new(row.x + 6.0, row.y + 11.0, 14.0, 14.0),
            if selected { pal.on_primary } else { pal.muted },
            ctx.cmds,
        );

        let auditionable = is_auditionable_item(item, vm.browser_category);
        let show_audition = auditionable && (hovered || selected);
        let right_reserve = if show_audition {
            30.0
        } else if hovered || dragging {
            16.0
        } else {
            8.0
        };
        let text_w = (row.width - 26.0 - right_reserve).max(0.0);
        ctx.text.draw_label(
            &item.name,
            &type_scale::LABEL_12,
            Rect::new(row.x + 26.0, row.y + 3.0, text_w, 16.0),
            TextAlign::Start,
            fg,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &item.subtitle,
            &type_scale::CAPTION_10,
            Rect::new(row.x + 26.0, row.y + 19.0, text_w, 14.0),
            TextAlign::Start,
            sub_fg,
            ctx.cmds,
        );

        if show_audition {
            let aud_r = layout
                .audition_rects
                .iter()
                .find(|&&(id, _)| id == item.id)
                .map_or_else(
                    || Rect::new(row.right() - 24.0, row.center().y - 10.0, 20.0, 20.0),
                    |&(_, r)| r,
                );
            draw_audition_speaker(ctx, aud_r, selected, aud_hovered, aud_pressed);
        } else if hovered || dragging {
            // Subtle drag-grip indicator communicating drag-to-insert capability
            let gx = row.right() - 10.0;
            let gy = row.center().y;
            let dot_col = if selected {
                pal.on_primary.with_alpha(0.65)
            } else {
                pal.muted.with_alpha(0.60)
            };
            for dy in [-4.0_f32, 0.0, 4.0] {
                for dx in [-2.0_f32, 2.0] {
                    ctx.cmds.push(Command::Circle {
                        center: Point::new(gx + dx, gy + dy),
                        radius: 1.0,
                        color: dot_col,
                    });
                }
            }
        }
    }

    // Vertical scrollbar when content exceeds viewport
    if layout.max_scroll_y > 1.0 {
        let track = Rect::new(
            vp.right() - 4.0,
            vp.y + 2.0,
            3.0,
            (vp.height - 4.0).max(12.0),
        );
        ctx.cmds.push(Command::Rect {
            rect: track,
            radius: 1.5,
            color: pal.line.with_alpha(0.45),
        });
        let ratio = (vp.height / layout.list_content_h.max(1.0)).clamp(0.12, 1.0);
        let thumb_h = (track.height * ratio).max(18.0).min(track.height);
        let scroll_t = (clamp_browser_scroll(layout, vm.browser_scroll_y) / layout.max_scroll_y)
            .clamp(0.0, 1.0);
        let thumb_y = track.y + (track.height - thumb_h) * scroll_t;
        ctx.cmds.push(Command::Rect {
            rect: Rect::new(track.x, thumb_y, track.width, thumb_h),
            radius: 1.5,
            color: pal.line_strong.with_alpha(0.85),
        });
    }

    ctx.cmds.push(Command::PopClip);
}

fn browser_item_icon(item: &BrowserItemVm, active_cat: BrowserCategory) -> Icon {
    match item.category {
        BrowserCategory::Samples => Icon::TrackAudio,
        BrowserCategory::Files => Icon::Folder,
        BrowserCategory::Clips => {
            if item.icon_kind == 0 {
                Icon::TrackMidi
            } else {
                Icon::TrackAudio
            }
        }
        BrowserCategory::Instruments => Icon::Synth,
        BrowserCategory::Effects => {
            if item.icon_kind == 1 {
                Icon::Filter
            } else {
                Icon::Reverb
            }
        }
        BrowserCategory::Presets | BrowserCategory::Devices => match active_cat {
            BrowserCategory::Samples => Icon::TrackAudio,
            BrowserCategory::Files => Icon::Folder,
            BrowserCategory::Clips => {
                if item.icon_kind == 0 {
                    Icon::TrackMidi
                } else {
                    Icon::TrackAudio
                }
            }
            _ => match item.icon_kind {
                0 => Icon::Synth,
                1 => Icon::Filter,
                _ => Icon::Reverb,
            },
        },
    }
}

fn draw_audition_speaker(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    selected_row: bool,
    hovered: bool,
    pressed: bool,
) {
    let pal = ctx.palette;
    let fill = if selected_row {
        if pressed {
            pal.on_primary.with_alpha(0.32)
        } else if hovered {
            pal.on_primary.with_alpha(0.24)
        } else {
            pal.on_primary.with_alpha(0.14)
        }
    } else if pressed {
        pal.select.with_alpha(0.28)
    } else if hovered {
        pal.select.with_alpha(0.18)
    } else {
        pal.sheet_3.with_alpha(0.85)
    };
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [radius::CHIP; 4],
        fill,
        border_width: if hovered { 1.0 } else { 0.0 },
        border_color: if selected_row {
            pal.on_primary.with_alpha(0.5)
        } else {
            pal.select.with_alpha(0.6)
        },
    });
    let fg = if selected_row {
        pal.on_primary
    } else if hovered || pressed {
        pal.select
    } else {
        pal.ink
    };
    let c = rect.center();
    // Play / speaker cone
    ctx.cmds.push(Command::Polygon {
        points: vec![
            Point::new(c.x - 5.0, c.y - 3.5),
            Point::new(c.x + 0.5, c.y),
            Point::new(c.x - 5.0, c.y + 3.5),
        ],
        color: fg,
    });
    // Concentric acoustic wave arcs
    ctx.cmds.push(Command::Arc {
        center: Point::new(c.x + 0.5, c.y),
        radius: 3.2,
        start: -0.75,
        sweep: 1.5,
        width: 1.15,
        color: fg.with_alpha(0.9),
    });
    ctx.cmds.push(Command::Arc {
        center: Point::new(c.x + 0.5, c.y),
        radius: 5.5,
        start: -0.70,
        sweep: 1.4,
        width: 1.0,
        color: fg.with_alpha(0.65),
    });
}

fn paint_assistant_tab(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    y: f32,
    layout: &SidebarHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);

    // 1. Live Loom Status & Context Header Card
    let status_r = Rect::new(rect.x + pad, y, inner_w, 66.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: status_r,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });

    let has_proposal = !vm.assistant_response.trim().is_empty();
    let has_prompt = !vm.assistant_prompt.trim().is_empty();
    let (status_col, status_txt) = if has_proposal {
        (pal.run, "提案就绪")
    } else if has_prompt {
        (pal.playhead, "待运行")
    } else {
        (pal.run, "就绪 · 原子提交")
    };
    ctx.cmds.push(Command::Circle {
        center: Point::new(status_r.x + 14.0, status_r.y + 18.0),
        radius: 3.5,
        color: status_col,
    });
    let badge_r = Rect::new(status_r.right() - 88.0, status_r.y + 10.0, 78.0, 16.0);
    ctx.text.draw_label(
        "Loom 编曲助手",
        &type_scale::LABEL_12,
        Rect::new(
            status_r.x + 24.0,
            status_r.y + 8.0,
            (badge_r.x - (status_r.x + 24.0) - 4.0).max(0.0),
            20.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.cmds.push(Command::RoundedRect {
        rect: badge_r,
        radii: [radius::CHIP; 4],
        fill: status_col.with_alpha(0.16),
        border_width: 0.75,
        border_color: status_col.with_alpha(0.45),
    });
    ctx.text.draw_label(
        status_txt,
        &type_scale::CAPTION_10,
        badge_r,
        TextAlign::Center,
        status_col,
        ctx.cmds,
    );

    let tr_name = vm.selected_track().map_or("未选轨道", |t| t.name.as_str());
    let clip_name = vm
        .selected_clip()
        .map_or("无选中片段", |c| c.title.as_str());
    let ctx_line1 = format!("上下文：{tr_name} › {clip_name}");
    ctx.text.draw_label(
        &ctx_line1,
        &type_scale::CAPTION_10,
        Rect::new(status_r.x + 10.0, status_r.y + 30.0, inner_w - 20.0, 14.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let key_lbl = if vm.key_signature.is_empty() {
        "未定调"
    } else {
        vm.key_signature.as_str()
    };
    let ctx_line2 = format!(
        "{:.0} BPM · {}/{} · {} · {:.1} LUFS",
        vm.bpm, vm.meter_num, vm.meter_den, key_lbl, vm.master_lufs
    );
    ctx.text.draw_label(
        &ctx_line2,
        &type_scale::MONO_10_5,
        Rect::new(status_r.x + 10.0, status_r.y + 46.0, inner_w - 20.0, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    // 2. Interactive Prompt Input + Send button
    let in_state = WidgetState::from_input(ID_ASSISTANT_INPUT, input);
    draw_well(layout.assistant_input, radius::CONTROL, None, pal, ctx.cmds);
    if in_state.focused {
        ctx.cmds.push(Command::Outline {
            rect: layout.assistant_input,
            radius: radius::CONTROL,
            width: 1.5,
            color: pal.select,
        });
    } else if in_state.hovered {
        ctx.cmds.push(Command::Outline {
            rect: layout.assistant_input,
            radius: radius::CONTROL,
            width: 1.0,
            color: pal.line_strong,
        });
    }
    let (prompt_display, prompt_fg) = if has_prompt {
        (vm.assistant_prompt.as_str(), pal.ink)
    } else {
        ("输入 Loom 指令或点击下方提案...", pal.muted)
    };
    ctx.text.draw_label(
        prompt_display,
        &type_scale::SMALL_10_5,
        layout.assistant_input.inflate_xy(-7.0, 0.0),
        TextAlign::Start,
        prompt_fg,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.assistant_send,
        Some("运行"),
        None,
        if has_prompt {
            PillVariant::Tinted(pal.select)
        } else {
            PillVariant::Neutral
        },
        WidgetState::from_input(ID_ASSISTANT_SEND, input).active(has_prompt),
    );

    // 3. Actionable Quick-Action Buttons
    ctx.text.draw_label(
        "快捷提案",
        &type_scale::CAPTION_10,
        Rect::new(
            rect.x + pad,
            layout.assistant_input.bottom() + 8.0,
            inner_w,
            14.0,
        ),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    for (idx, &(lbl, _)) in ASSISTANT_QUICK_PROMPTS.iter().enumerate() {
        let wid = ID_ASSISTANT_ACTION_BASE.child(idx as u64);
        draw_pill_button(
            ctx,
            layout.assistant_actions[idx],
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(wid, input),
        );
    }

    // 4. Loom Proposal / Live Diagnostic Card
    let prop_top = layout.assistant_actions[2].bottom() + 8.0;
    let prop_h = (rect.bottom() - prop_top - 10.0).max(96.0);
    let prop_r = Rect::new(rect.x + pad, prop_top, inner_w, prop_h);
    ctx.cmds.push(Command::RoundedRect {
        rect: prop_r,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: if has_proposal {
            pal.run.with_alpha(0.55)
        } else {
            pal.line
        },
    });
    let card_title = if has_proposal {
        "Loom 提案预览"
    } else {
        "当前工程诊断"
    };
    ctx.text.draw_label(
        card_title,
        &type_scale::LABEL_12,
        Rect::new(prop_r.x + 10.0, prop_r.y + 8.0, prop_r.width - 20.0, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    let body_r = Rect::new(
        prop_r.x + 10.0,
        prop_r.y + 28.0,
        (prop_r.width - 20.0).max(20.0),
        (layout.assistant_apply.y - (prop_r.y + 28.0) - 8.0).max(24.0),
    );
    let body_text = if has_proposal {
        vm.assistant_response.clone()
    } else {
        let lufs_delta = vm.master_lufs - vm.lufs_target;
        let non_master = vm
            .tracks
            .iter()
            .filter(|t| t.kind != TrackKindVm::Master)
            .count();
        let takes_hint = if vm.comp_takes.is_empty() {
            String::new()
        } else {
            format!(" · Comp {} 条录音", vm.comp_takes.len())
        };
        format!(
            "工程「{}」含 {} 条轨道、{} 个片段，当前轨道挂载 {} 台设备{}。主总线 {:+.1} dB 偏离目标 {:.0} LUFS。所有 Loom 提案均在离音轨暂存，确认后原子提交且支持一键撤销。",
            vm.project_title,
            non_master,
            vm.clips.len(),
            vm.devices.len(),
            takes_hint,
            lufs_delta,
            vm.lufs_target
        )
    };
    ctx.cmds.push(Command::PushClip(body_r));
    let shaped = ctx
        .text
        .shape_wrapped(&body_text, &type_scale::SMALL_10_5, body_r.width);
    ctx.text.draw(
        &shaped,
        Point::new(body_r.x, body_r.y),
        if has_proposal { pal.ink } else { pal.sub },
        ctx.cmds,
    );
    ctx.cmds.push(Command::PopClip);

    let apply_lbl = if has_proposal {
        "确认提交"
    } else {
        "生成建议"
    };
    let dismiss_lbl = if has_proposal {
        "清除提案"
    } else {
        "重置指令"
    };
    draw_pill_button(
        ctx,
        layout.assistant_apply,
        Some(apply_lbl),
        None,
        PillVariant::Tinted(if has_proposal { pal.run } else { pal.select }),
        WidgetState::from_input(ID_ASSISTANT_APPLY, input).active(has_proposal),
    );
    draw_pill_button(
        ctx,
        layout.assistant_dismiss,
        Some(dismiss_lbl),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_ASSISTANT_DISMISS, input),
    );
}

fn paint_project_tab(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    y: f32,
    layout: &SidebarHits,
    vm: &StudioViewModel,
    input: &InputState,
) {
    let pal = ctx.palette;
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);

    // 1. Project Metadata Card + Save action
    let meta_r = Rect::new(rect.x + pad, y, inner_w, 74.0);
    ctx.cmds.push(Command::RoundedRect {
        rect: meta_r,
        radii: [radius::CARD; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line,
    });
    ctx.text.draw_label(
        &vm.project_title,
        &type_scale::LABEL_13,
        Rect::new(
            meta_r.x + 10.0,
            meta_r.y + 8.0,
            (layout.project_save.x - meta_r.x - 14.0).max(40.0),
            20.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.project_save,
        Some("保存"),
        Some(Icon::Save),
        if vm.is_dirty {
            PillVariant::Tinted(pal.playhead)
        } else {
            PillVariant::Neutral
        },
        WidgetState::from_input(ID_PROJ_SAVE, input).active(vm.is_dirty),
    );

    let status_str = if !vm.save_status.is_empty() {
        vm.save_status.as_str()
    } else if vm.is_dirty {
        "未保存"
    } else {
        "已保存"
    };
    let key_str = if vm.key_signature.is_empty() {
        "未定调"
    } else {
        vm.key_signature.as_str()
    };
    let tempo_line = format!(
        "{status_str} · {:.1} BPM · {}/{} · {key_str}",
        vm.bpm, vm.meter_num, vm.meter_den
    );
    ctx.text.draw_label(
        &tempo_line,
        &type_scale::CAPTION_10,
        Rect::new(meta_r.x + 10.0, meta_r.y + 34.0, inner_w - 20.0, 14.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let stats_line = format!(
        "{} 轨道 · {} 片段 · Master {:.1} LUFS",
        vm.tracks.len(),
        vm.clips.len(),
        vm.master_lufs
    );
    ctx.text.draw_label(
        &stats_line,
        &type_scale::MONO_10_5,
        Rect::new(meta_r.x + 10.0, meta_r.y + 52.0, inner_w - 20.0, 14.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    // 2. Active Tracks Section
    let tr_hdr_y = layout.project_tracks_viewport.y - 18.0;
    ctx.text.draw_label(
        "活动轨道",
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, tr_hdr_y, inner_w - 36.0, 16.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let tr_cnt = format!("{}", vm.tracks.len());
    ctx.text.draw_label(
        &tr_cnt,
        &type_scale::MONO_10_5,
        Rect::new(rect.right() - pad - 32.0, tr_hdr_y, 32.0, 16.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    ctx.cmds
        .push(Command::PushClip(layout.project_tracks_viewport));
    if layout.project_tracks.is_empty() {
        ctx.text.draw_label(
            "工程暂无轨道",
            &type_scale::SMALL_10_5,
            layout.project_tracks_viewport,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
    } else {
        for &(tid, r) in &layout.project_tracks {
            let Some(tr) = vm.tracks.iter().find(|t| t.id == tid) else {
                continue;
            };
            let wid = ID_PROJ_TRACK_BASE.child(tid);
            let selected = tid == vm.selected_track_id;
            let hovered = input.hovered() == Some(wid);
            let bg = if selected {
                pal.select.with_alpha(0.16)
            } else if hovered {
                pal.sheet_2
            } else {
                pal.sheet_2.with_alpha(0.45)
            };
            ctx.cmds.push(Command::RoundedRect {
                rect: r,
                radii: [radius::CHIP; 4],
                fill: bg,
                border_width: if selected { 1.0 } else { 0.5 },
                border_color: if selected { pal.select } else { pal.line },
            });
            let tcol = tr.custom_color.unwrap_or_else(|| tr.hue.color(ctx.theme));
            ctx.cmds.push(Command::Circle {
                center: Point::new(r.x + 10.0, r.center().y),
                radius: 3.5,
                color: tcol,
            });
            let kind_tag = match tr.kind {
                TrackKindVm::Midi => "MIDI",
                TrackKindVm::Audio => "Audio",
                TrackKindVm::Group => "Group",
                TrackKindVm::Return => "Ret",
                TrackKindVm::Master => "Master",
            };
            ctx.text.draw_label(
                &tr.name,
                &type_scale::SMALL_10_5,
                Rect::new(
                    r.x + 20.0,
                    r.y,
                    (r.right() - 92.0 - (r.x + 20.0)).max(0.0),
                    r.height,
                ),
                TextAlign::Start,
                if tr.mute { pal.muted } else { pal.ink },
                ctx.cmds,
            );
            let ms_tag = match (tr.mute, tr.solo) {
                (true, true) => "M/S ",
                (true, false) => "M ",
                (false, true) => "S ",
                (false, false) => "",
            };
            let right_lbl = format!("{ms_tag}{kind_tag} · {:+.1}", tr.gain_db);
            ctx.text.draw_label(
                &right_lbl,
                &type_scale::MONO_10_5,
                Rect::new(r.right() - 88.0, r.y, 82.0, r.height),
                TextAlign::End,
                if tr.solo { pal.playhead } else { pal.muted },
                ctx.cmds,
            );
        }
    }
    ctx.cmds.push(Command::PopClip);

    // 3. Active Track Devices Section
    let dev_hdr_y = layout.project_devices_viewport.y - 18.0;
    let sel_tr_name = vm.selected_track().map_or("当前轨道", |t| t.name.as_str());
    let dev_hdr = format!("设备链 · {sel_tr_name}");
    ctx.text.draw_label(
        &dev_hdr,
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, dev_hdr_y, inner_w - 36.0, 16.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    let dev_cnt = format!("{}", vm.devices.len());
    ctx.text.draw_label(
        &dev_cnt,
        &type_scale::MONO_10_5,
        Rect::new(rect.right() - pad - 32.0, dev_hdr_y, 32.0, 16.0),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    ctx.cmds
        .push(Command::PushClip(layout.project_devices_viewport));
    if layout.project_devices.is_empty() {
        ctx.text.draw_label(
            "当前轨道暂无挂载设备",
            &type_scale::SMALL_10_5,
            layout.project_devices_viewport,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
    } else {
        for (idx, &(did, r)) in layout.project_devices.iter().enumerate() {
            let Some(dev) = vm.devices.iter().find(|d| d.id == did) else {
                continue;
            };
            let wid = ID_PROJ_DEVICE_BASE.child(did);
            let byp_wid = ID_PROJ_DEVICE_BYPASS_BASE.child(did);
            let selected = did == vm.selected_device_id;
            let hovered = input.hovered() == Some(wid) || input.hovered() == Some(byp_wid);
            ctx.cmds.push(Command::RoundedRect {
                rect: r,
                radii: [radius::CHIP; 4],
                fill: if selected {
                    pal.select.with_alpha(0.16)
                } else if hovered {
                    pal.sheet_2
                } else {
                    pal.sheet_2.with_alpha(0.45)
                },
                border_width: if selected { 1.0 } else { 0.5 },
                border_color: if selected { pal.select } else { pal.line },
            });
            let dot_center = layout
                .project_device_bypasses
                .get(idx)
                .map_or(Point::new(r.x + 12.0, r.center().y), |&(_, br)| br.center());
            ctx.cmds.push(Command::Circle {
                center: dot_center,
                radius: 3.5,
                color: if dev.enabled { pal.run } else { pal.muted },
            });
            ctx.text.draw_label(
                &dev.name,
                &type_scale::SMALL_10_5,
                Rect::new(
                    r.x + 22.0,
                    r.y,
                    (r.right() - 76.0 - (r.x + 22.0)).max(0.0),
                    r.height,
                ),
                TextAlign::Start,
                if dev.enabled { pal.ink } else { pal.muted },
                ctx.cmds,
            );
            ctx.text.draw_label(
                &dev.preset,
                &type_scale::CAPTION_10,
                Rect::new(r.right() - 72.0, r.y, 66.0, r.height),
                TextAlign::End,
                pal.muted,
                ctx.cmds,
            );
        }
    }
    ctx.cmds.push(Command::PopClip);

    // 4. Export Actions Footer
    let exp_hdr_y = layout.project_export_wav.y - 18.0;
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x + pad, exp_hdr_y - 4.0),
        to: Point::new(rect.right() - pad, exp_hdr_y - 4.0),
        width: 1.0,
        color: pal.line,
    });
    ctx.text.draw_label(
        "导出与归档",
        &type_scale::CAPTION_10,
        Rect::new(rect.x + pad, exp_hdr_y, inner_w, 16.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.project_export_wav,
        Some("导出 WAV 音频"),
        Some(Icon::Export),
        PillVariant::Tinted(pal.select),
        WidgetState::from_input(ID_PROJ_EXPORT_WAV, input),
    );
    draw_pill_button(
        ctx,
        layout.project_export_midi,
        Some("导出 MIDI"),
        Some(Icon::TrackMidi),
        PillVariant::Neutral,
        WidgetState::from_input(ID_PROJ_EXPORT_MIDI, input),
    );
    draw_pill_button(
        ctx,
        layout.project_export_dawproject,
        Some("DAWproject"),
        Some(Icon::Folder),
        PillVariant::Neutral,
        WidgetState::from_input(ID_PROJ_EXPORT_DAWPROJECT, input),
    );
}
