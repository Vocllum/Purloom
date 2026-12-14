//! Right sidebar for local analysis, browsing and project actions.

mod assistant;
mod browser;
mod project;
pub(crate) use project::ProjectScroll;
#[cfg(test)]
mod project_tests;

use purloom_gfx::{Command, Rect};
use purloom_ui_core::{
    radius, CursorIcon, HitRegion, HitStack, InputState, RightTab, Sense, WidgetId, Workspace,
    ZLayer,
};
use purloom_widgets::{
    draw_layout_edit_outline, draw_pill_button, draw_search_field, draw_sheet, draw_well, PaintCtx,
    PillVariant, WidgetState,
};

use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel};

pub const ID_SEARCH: WidgetId = WidgetId::named("sidebar.search");
pub const ID_SEARCH_CLEAR: WidgetId = WidgetId::named("sidebar.search.clear");
pub use assistant::{
    ID_ASSISTANT_CLEAR, ID_ASSISTANT_EXPAND, ID_ASSISTANT_INPUT, ID_ASSISTANT_QUICK,
    ID_ASSISTANT_SEND, QUICK_PROMPTS,
};
pub const ID_TAB_ASSISTANT: WidgetId = WidgetId::named("sidebar.tab.assistant");
pub(crate) const TABS: [(WidgetId, RightTab, &str); 3] = [
    (ID_TAB_ASSISTANT, RightTab::Assistant, "AI 助手"),
    (ID_TAB_BROWSER, RightTab::Browser, "浏览器"),
    (ID_TAB_PROJECT, RightTab::Project, "项目"),
];
pub const ID_TAB_BROWSER: WidgetId = WidgetId::named("sidebar.tab.browser");
pub const ID_TAB_PROJECT: WidgetId = WidgetId::named("sidebar.tab.project");
pub const ID_CAT_BASE: WidgetId = WidgetId::named("sidebar.cat");
pub const ID_SUBCAT_ALL: WidgetId = WidgetId::named("sidebar.subcat.all");
pub const ID_SUBCAT_INSTRUMENTS: WidgetId = WidgetId::named("sidebar.subcat.instruments");
pub const ID_SUBCAT_EFFECTS: WidgetId = WidgetId::named("sidebar.subcat.effects");
pub const ID_BROWSER_LIST: WidgetId = WidgetId::named("sidebar.browser.list");
pub const ID_ITEM_BASE: WidgetId = WidgetId::named("sidebar.item");
pub const ID_ITEM_AUDITION_BASE: WidgetId = WidgetId::named("sidebar.item.audition");

pub const ID_PROJ_SAVE: WidgetId = WidgetId::named("sidebar.project.save");
const ID_PROJ_TRACK_LIST: WidgetId = WidgetId::named("sidebar.project.tracks.list");
const ID_PROJ_DEVICE_LIST: WidgetId = WidgetId::named("sidebar.project.devices.list");
pub const ID_PROJ_TRACK_BASE: WidgetId = WidgetId::named("sidebar.project.track");
pub const ID_PROJ_DEVICE_BASE: WidgetId = WidgetId::named("sidebar.project.device");
pub const ID_PROJ_DEVICE_BYPASS_BASE: WidgetId = WidgetId::named("sidebar.project.device.bypass");
pub const ID_PROJ_EXPORT_WAV: WidgetId = WidgetId::named("sidebar.project.export.wav");
pub const ID_PROJ_EXPORT_MIDI: WidgetId = WidgetId::named("sidebar.project.export.midi");
pub const ID_PROJ_EXPORT_DAWPROJECT: WidgetId =
    WidgetId::named("sidebar.project.export.dawproject");

const CUE_FOOTER_H: f32 = 54.0;
const ROW_H: f32 = 36.0;
const ROW_STEP: f32 = 38.0;
const SECTION_H: f32 = 22.0;
const SECTION_GAP: f32 = 8.0;

#[derive(Clone, Debug, Default)]
pub struct SidebarHits {
    pub search_rect: Rect,
    pub search_clear: Option<Rect>,
    pub tab_rects: [Rect; 3],
    tab_bar: Rect,
    assistant: assistant::Layout,
    pub cat_rects: [Rect; 5],
    pub subcat_rects: Option<[Rect; 3]>,
    pub list_viewport: Rect,
    cue_footer: Option<Rect>,
    pub list_content_h: f32,
    pub max_scroll_y: f32,
    pub section_headers: Vec<(String, usize, Rect)>,
    pub item_rects: Vec<(u64, Rect)>,
    pub audition_rects: Vec<(u64, Rect)>,
    pub project_save: Rect,
    pub project_tracks_viewport: Rect,
    pub project_tracks: Vec<(u64, Rect)>,
    project_tracks_thumb: Option<Rect>,
    pub project_devices_viewport: Rect,
    pub project_devices: Vec<(u64, Rect)>,
    project_devices_thumb: Option<Rect>,
    pub project_device_bypasses: Vec<(u64, Rect)>,
    pub project_export_wav: Rect,
    pub project_export_midi: Rect,
    pub project_export_dawproject: Rect,
}

/// Returns the canonical Browser group tag (`Instruments`, `Effects`, `Presets`, `Samples`,
/// `Clips`, `Files`) for `item` under `active_cat`.
pub fn browser_group_tag(item: &BrowserItemVm, active_cat: BrowserCategory) -> &'static str {
    browser_group(item, active_cat).0
}

fn browser_group(
    item: &BrowserItemVm,
    active_cat: BrowserCategory,
) -> (&'static str, &'static str) {
    let category = if item.category == BrowserCategory::Devices {
        active_cat
    } else {
        item.category
    };
    match category {
        BrowserCategory::Devices if item.icon_kind == 0 => ("Instruments", "乐器"),
        BrowserCategory::Instruments => ("Instruments", "乐器"),
        BrowserCategory::Devices | BrowserCategory::Effects => ("Effects", "效果"),
        BrowserCategory::Presets => ("Presets", "预设"),
        BrowserCategory::Samples => ("Samples", "采样"),
        BrowserCategory::Clips => ("Clips", "片段"),
        BrowserCategory::Files => ("Files", "文件"),
    }
}

pub fn browser_section_header(item: &BrowserItemVm, active_cat: BrowserCategory) -> String {
    let (tag, group) = browser_group(item, active_cat);
    let raw = item.section.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case(tag) {
        group.to_owned()
    } else if raw.contains(group) {
        raw.to_owned()
    } else if let Some(rest) = raw.strip_prefix(tag) {
        format!("{group}{rest}")
    } else {
        format!("{group} · {raw}")
    }
}

pub fn browser_item_matches(
    item: &BrowserItemVm,
    category: BrowserCategory,
    query_lower: &str,
) -> bool {
    query_lower.is_empty()
        || item.name.to_lowercase().contains(query_lower)
        || item.subtitle.to_lowercase().contains(query_lower)
        || browser_section_header(item, category)
            .to_lowercase()
            .contains(query_lower)
        || browser_group_tag(item, category)
            .to_ascii_lowercase()
            .contains(query_lower)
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
        .filter(|item| browser_item_matches(item, vm.browser_category, &q))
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
    layout_sidebar_with_scroll(rect, vm, &mut ProjectScroll::default())
}

pub(crate) fn layout_sidebar_with_scroll(
    rect: Rect,
    vm: &StudioViewModel,
    scroll: &mut ProjectScroll,
) -> SidebarHits {
    let pad = 10.0;
    let inner_w = (rect.width - pad * 2.0).max(0.0);
    let tab_r = Rect::new(rect.x + pad, rect.y + 10.0, inner_w, 28.0);
    let search_rect = Rect::new(tab_r.x, tab_r.bottom() + 8.0, inner_w, 26.0);
    let search_clear = (!vm.browser_query.is_empty()).then(|| {
        Rect::new(
            search_rect.right() - 8.0 - 14.0,
            search_rect.center().y - 7.0,
            14.0,
            14.0,
        )
    });

    let tw = (tab_r.width - 4.0).max(0.0) / 3.0;
    let tab_rects =
        std::array::from_fn(|i| Rect::new(tab_r.x + 2.0 + tw * i as f32, tab_r.y + 2.0, tw, 24.0));
    let cat_y = search_rect.bottom() + 8.0;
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
    let available_h = (rect.bottom() - list_top - 8.0).max(0.0);
    let cue_footer = (available_h >= 120.0 && rect.width >= 160.0).then(|| {
        Rect::new(
            rect.x + pad,
            rect.bottom() - 8.0 - CUE_FOOTER_H,
            inner_w,
            CUE_FOOTER_H,
        )
    });
    let list_viewport = Rect::new(
        rect.x + pad,
        list_top,
        inner_w,
        cue_footer.map_or(available_h, |footer| footer.y - list_top - 6.0),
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

    let content_y = tab_r.bottom() + 8.0;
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
    let (project_tracks, project_tracks_thumb) = scroll
        .tracks
        .layout(project_tracks_viewport, vm.tracks.iter().map(|t| t.id));

    let dev_sec_top = mid_top + tracks_sec_h + 4.0;
    let project_devices_viewport = Rect::new(
        rect.x + pad,
        dev_sec_top + 18.0,
        inner_w,
        (export_top - (dev_sec_top + 18.0) - 8.0).max(24.0),
    );
    if scroll.track_id != vm.selected_track_id {
        scroll.track_id = vm.selected_track_id;
        scroll.devices.offset = 0.0;
    }
    let (project_devices, project_devices_thumb) = scroll
        .devices
        .layout(project_devices_viewport, vm.devices.iter().map(|d| d.id));
    let project_device_bypasses = project_devices
        .iter()
        .map(|&(id, r)| (id, Rect::new(r.x + 2.0, r.center().y - 10.0, 20.0, 20.0)))
        .collect();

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
        tab_bar: tab_r,
        assistant: assistant::Layout::new(
            Rect::new(
                tab_r.x,
                content_y,
                inner_w,
                (rect.bottom() - pad - content_y).max(0.0),
            ),
            vm,
        ),
        cat_rects,
        subcat_rects,
        list_viewport,
        cue_footer,
        list_content_h: content_h,
        max_scroll_y,
        section_headers,
        item_rects,
        audition_rects,
        project_save,
        project_tracks_viewport,
        project_tracks,
        project_tracks_thumb,
        project_devices_viewport,
        project_devices,
        project_devices_thumb,
        project_device_bypasses,
        project_export_wav,
        project_export_midi,
        project_export_dawproject,
    }
}

pub fn register_sidebar_hits(layout: &SidebarHits, ws: &Workspace, hits: &mut HitStack) {
    for ((id, _, _), r) in TABS.into_iter().zip(layout.tab_rects) {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::HOVER | Sense::FOCUS)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::Pointer),
        );
    }

    match ws.right_tab {
        RightTab::Assistant => layout.assistant.register(hits),
        RightTab::Browser => {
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
            if layout.project_tracks_thumb.is_some() {
                hits.add(
                    HitRegion::new(
                        ID_PROJ_TRACK_LIST,
                        layout.project_tracks_viewport,
                        Sense::SCROLL,
                    )
                    .layer(ZLayer::Base),
                );
            }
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

            if layout.project_devices_thumb.is_some() {
                hits.add(
                    HitRegion::new(
                        ID_PROJ_DEVICE_LIST,
                        layout.project_devices_viewport,
                        Sense::SCROLL,
                    )
                    .layer(ZLayer::Base),
                );
            }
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
                    .cursor(CursorIcon::Pointer),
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

    draw_well(
        layout.tab_bar,
        radius::CONTROL + 2.0,
        Some(ctx.palette.well),
        ctx.palette,
        ctx.cmds,
    );
    for ((id, tab, label), r) in TABS.into_iter().zip(layout.tab_rects) {
        let state = WidgetState {
            active: ws.right_tab == tab,
            ..WidgetState::from_input(id, input)
        };
        draw_pill_button(ctx, r, Some(label), None, PillVariant::Ghost, state);
    }
    match ws.right_tab {
        RightTab::Assistant => layout.assistant.paint(ctx, vm, input),
        RightTab::Browser => {
            let _ = draw_search_field(
                ctx,
                layout.search_rect,
                &vm.browser_query,
                "搜索设备、预设、采样",
                WidgetState::from_input(ID_SEARCH, input),
            );

            browser::paint_browser(ctx, rect, layout, vm, input);
        }
        RightTab::Project => {
            project::paint_project_tab(ctx, rect, layout.tab_bar.bottom() + 8.0, layout, vm, input)
        }
    }

    ctx.cmds.push(Command::PopClip);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{V2Action, V2Workbench};
    use purloom_gfx::Point;
    use purloom_ui_core::{InputEvent, Key, Modifiers, PointerButton};

    fn sample_browser() -> StudioViewModel {
        let mut vm = StudioViewModel::empty(None);
        vm.browser_category = BrowserCategory::Samples;
        vm.browser_items = (1..=12)
            .map(|id| BrowserItemVm {
                id,
                category: BrowserCategory::Samples,
                ..Default::default()
            })
            .collect();
        vm
    }

    #[test]
    fn browser_rail_last_sample_and_audition_fit_above_cue() {
        let rect = Rect::new(50.0, 20.0, 240.0, 350.0);
        let mut vm = sample_browser();
        vm.browser_scroll_y = f32::MAX;
        let layout = layout_sidebar(rect, &vm);
        let (id, row) = *layout.item_rects.last().unwrap();
        let (audition_id, button) = *layout.audition_rects.last().unwrap();
        assert_eq!(id, 12);
        assert_eq!(id, audition_id);
        assert!(row.bottom() <= rect.bottom() - 8.0 - 54.0 - 6.0);
        assert!(row.y >= layout.list_viewport.y);
        let mut hits = HitStack::new();
        register_sidebar_hits(&layout, &Workspace::default(), &mut hits);
        assert_eq!(
            hits.hit(row.center(), Sense::CLICK).map(|hit| hit.id),
            Some(ID_ITEM_BASE.child(id))
        );
        assert_eq!(
            hits.hit(button.center(), Sense::CLICK).map(|hit| hit.id),
            Some(ID_ITEM_AUDITION_BASE.child(id))
        );
    }

    #[test]
    fn browser_rail_cue_does_not_hit_obscured_samples() {
        let rect = Rect::new(50.0, 20.0, 240.0, 350.0);
        let layout = layout_sidebar(rect, &sample_browser());
        let mut hits = HitStack::new();
        register_sidebar_hits(&layout, &Workspace::default(), &mut hits);
        let cue_center = Point::new(rect.center().x, rect.bottom() - 8.0 - 27.0);
        for sense in [Sense::CLICK, Sense::DRAG, Sense::SCROLL] {
            assert!(hits.hit(cue_center, sense).is_none());
        }
    }

    #[test]
    fn browser_rail_compact_mode_uses_full_height_without_cue() {
        let vm = sample_browser();
        for (width, height) in [(159.0, 350.0), (240.0, 230.0)] {
            let rect = Rect::new(50.0, 20.0, width, height);
            let layout = layout_sidebar(rect, &vm);
            assert_eq!(layout.list_viewport.bottom(), rect.bottom() - 8.0);
        }
    }

    fn search_and_enter(query: char) -> Vec<V2Action> {
        let mut vm = StudioViewModel::empty(None);
        vm.browser_category = BrowserCategory::Devices;
        vm.browser_items = [(37, "混响"), (214, "峰值均衡"), (509, "压缩")]
            .into_iter()
            .map(|(id, name)| BrowserItemVm {
                id,
                name: name.to_owned(),
                selected: id == 509,
                category: BrowserCategory::Effects,
                ..Default::default()
            })
            .collect();
        let mut wb = V2Workbench::bundled_for_tests(vm);
        wb.frame(1280, 720, 1.0, 0.016, &[]);
        let pos = wb.hits.get(ID_SEARCH).unwrap().rect.center();
        let click = [
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.1,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 0.12,
            },
        ];
        wb.frame(1280, 720, 1.0, 0.016, &click);
        assert_eq!(wb.input.focus(), Some(ID_SEARCH));
        let events = [Key::Char(query), Key::Enter].map(|key| InputEvent::Key {
            key,
            mods: Modifiers::default(),
        });
        wb.frame(1280, 720, 1.0, 0.016, &events).actions
    }

    #[test]
    fn browser_rail_same_frame_enter_uses_a_matching_catalog_id() {
        assert_eq!(
            search_and_enter('峰'),
            vec![
                V2Action::SetBrowserQuery("峰".to_owned()),
                V2Action::TriggerBrowserItem(214),
            ]
        );
        assert_eq!(
            search_and_enter('效'),
            vec![
                V2Action::SetBrowserQuery("效".to_owned()),
                V2Action::TriggerBrowserItem(509),
            ]
        );
    }

    #[test]
    fn browser_rail_same_frame_enter_on_no_results_does_not_insert() {
        assert_eq!(
            search_and_enter('空'),
            vec![V2Action::SetBrowserQuery("空".to_owned())]
        );
    }
}
