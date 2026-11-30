//! Right 260–292px Sidebar Sheet: top search input (`搜索设备、预设、采样`), `助手 | 浏览器 | 项目`
//! tabs (Assistant closed by default per D28), grouped & scrollable Browser with drag-ready rows
//! and audition indicators, interactive Loom Assistant tab, and real Project overview/export tab.

mod assistant;
mod browser;
mod project;

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{
    radius, CursorIcon, HitRegion, HitStack, InputState, RightTab, Sense, WidgetId, Workspace,
    ZLayer,
};
use purloom_widgets::{
    draw_layout_edit_outline, draw_search_field, draw_segmented_control, draw_sheet, PaintCtx,
    SegmentItem, WidgetState,
};

use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel};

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
        RightTab::Browser => browser::paint_browser(ctx, rect, layout, vm, input),
        RightTab::Assistant => assistant::paint_assistant_tab(
            ctx,
            rect,
            tab_bar.bottom() + 10.0,
            layout,
            vm,
            input,
        ),
        RightTab::Project => project::paint_project_tab(
            ctx,
            rect,
            tab_bar.bottom() + 10.0,
            layout,
            vm,
            input,
        ),
    }

    ctx.cmds.push(Command::PopClip);
}
