use super::{ID_CAT_BASE, ID_SUBCAT_ALL, ID_SUBCAT_EFFECTS, ID_SUBCAT_INSTRUMENTS};
use crate::snapshot::{BrowserCategory, BrowserItemVm, StudioViewModel};
use purloom_ui_core::WidgetId;

pub(super) const CATEGORIES: [(BrowserCategory, &str); 5] = [
    (BrowserCategory::Devices, "设备"),
    (BrowserCategory::Presets, "预设"),
    (BrowserCategory::Samples, "采样"),
    (BrowserCategory::Clips, "片段"),
    (BrowserCategory::Files, "文件"),
];

pub(crate) fn category_for_button(id: WidgetId) -> Option<BrowserCategory> {
    if id == ID_SUBCAT_ALL {
        return Some(BrowserCategory::Devices);
    }
    if id == ID_SUBCAT_INSTRUMENTS {
        return Some(BrowserCategory::Instruments);
    }
    if id == ID_SUBCAT_EFFECTS {
        return Some(BrowserCategory::Effects);
    }
    CATEGORIES
        .iter()
        .enumerate()
        .find_map(|(i, &(cat, _))| (id == ID_CAT_BASE.child(i as u64)).then_some(cat))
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

/// Only offer the cue control for media routed to the isolated preview bus.
pub fn is_auditionable_item(item: &BrowserItemVm, active_cat: BrowserCategory) -> bool {
    if item.category == BrowserCategory::Presets {
        return crate::snapshot::browser_preset_has_preview(&item.entry_key);
    }
    if item.entry_key.starts_with("asset:") || item.entry_key.starts_with("sample:") {
        return true;
    }
    if item.entry_key.starts_with("clip:") || item.category == BrowserCategory::Clips {
        return item.icon_kind != 0;
    }
    item.category == BrowserCategory::Samples
        || (item.entry_key.is_empty()
            && item.category == BrowserCategory::Devices
            && active_cat == BrowserCategory::Samples)
}

pub(crate) fn cue_key(item: &BrowserItemVm) -> std::borrow::Cow<'_, str> {
    if item.entry_key.is_empty() {
        format!("row:{:?}:{}", item.category, item.id).into()
    } else {
        item.entry_key.as_str().into()
    }
}

pub(super) struct Catalog {
    pub(super) indices: Vec<usize>,
    pub(super) sections: Vec<(String, usize)>,
}

impl Catalog {
    pub(super) fn new(vm: &StudioViewModel) -> Self {
        let cat = vm.browser_category;
        let q = vm.browser_query.trim().to_lowercase();
        let mut groups = Vec::<(String, Vec<usize>)>::new();
        for (i, item) in vm.browser_items.iter().enumerate() {
            if matches!(cat, BrowserCategory::Instruments | BrowserCategory::Effects) {
                let family = match item.category {
                    BrowserCategory::Devices if item.icon_kind == 0 => BrowserCategory::Instruments,
                    BrowserCategory::Devices => BrowserCategory::Effects,
                    family => family,
                };
                if family != cat {
                    continue;
                }
            }
            if !browser_item_matches(item, cat, &q) {
                continue;
            }
            let section = browser_section_header(item, cat);
            if let Some((_, rows)) = groups.iter_mut().find(|(name, _)| *name == section) {
                rows.push(i);
            } else {
                groups.push((section, vec![i]));
            }
        }
        let mut indices = Vec::with_capacity(vm.browser_items.len());
        let mut sections = Vec::with_capacity(groups.len());
        for (title, group) in groups {
            sections.push((title, group.len()));
            indices.extend(group);
        }
        Self { indices, sections }
    }
}

pub(crate) fn filtered_browser_items(vm: &StudioViewModel) -> Vec<&BrowserItemVm> {
    Catalog::new(vm)
        .indices
        .into_iter()
        .map(|n| &vm.browser_items[n])
        .collect()
}
