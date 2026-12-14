use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use purloom_core::TrackId;
use purloom_devices::factory::TEMPLATES;
use purloom_devices::{factory_device_meta, FactoryCategory};
use purloom_features::{
    group_browser_items_by_section, BrowserCategory, BrowserItemVm, ClipKindVm, StudioViewModel,
};

use crate::studio::{BrowserId, CatalogCategory, CatalogEntry, CatalogEntryId, Studio};

use super::V2SyncState;

fn is_browser_visible_device(kind: &str) -> bool {
    if TEMPLATES.iter().any(|tpl| tpl.kind == kind) {
        return true;
    }
    let Some(meta) = factory_device_meta(kind) else {
        return true;
    };
    if meta.category == FactoryCategory::Utility {
        return false;
    }
    // Hide duplicate raw leaf aliases when a factory suite already exposes the device.
    !matches!(
        kind,
        "purloom.gain"
            | "purloom.peq"
            | "purloom.feedback_delay"
            | "purloom.osc"
            | "purloom.wavetable-osc"
            | "purloom.fm-voice"
            | "purloom.drum-pad-bank"
    )
}

fn compact_path_subtitle(path: &Path, project_folder: Option<&Path>) -> String {
    if let Some(rel) = project_folder.and_then(|root| path.strip_prefix(root).ok()) {
        let text = rel.to_string_lossy().replace('\\', "/");
        if !text.is_empty() {
            return text;
        }
    }
    let parent = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str());
    let file = path.file_name().and_then(|s| s.to_str());
    match (parent, file) {
        (Some(p), Some(f)) => format!("{p}/{f}"),
        (_, Some(f)) => f.to_owned(),
        _ => path.display().to_string(),
    }
}

fn file_stem_name(rel_path: &str) -> String {
    Path::new(rel_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(rel_path)
        .to_owned()
}

fn browser_icon_for_device(kind: &str, cat: CatalogCategory) -> u8 {
    match cat {
        CatalogCategory::Instruments => 0,
        CatalogCategory::Effects | CatalogCategory::Modulators => {
            if kind.contains("eq")
                || kind.contains("lowpass")
                || kind.contains("filter")
                || cat == CatalogCategory::Modulators
            {
                1
            } else {
                2
            }
        }
        _ => 2,
    }
}

pub(super) fn sync_browser_items(
    studio: &Studio,
    vm: &mut StudioViewModel,
    sync: &mut V2SyncState,
    selected_browser_id: Option<u64>,
) {
    sync.browser_map.clear();
    sync.browser_catalog_map.clear();
    sync.browser_clip_targets.clear();

    let mut items = Vec::new();
    let mut next_id = 1_u64;
    let query = vm.browser_query.trim();
    let query_lower = query.to_lowercase();

    // Map factory template kinds to legacy BrowserId so TriggerBrowserItem stays compatible
    // with callers using either `browser_catalog_target` or `browser_target`.
    let mut suite_browser_ids: BTreeMap<String, BrowserId> = BTreeMap::new();
    for entry in studio.browser_entries("") {
        match &entry.id {
            BrowserId::FactorySuite { kind, .. } | BrowserId::FactoryEffect { kind, .. } => {
                suite_browser_ids.insert(kind.clone(), entry.id);
            }
            BrowserId::Asset(_) => {}
        }
    }

    let project_folder = studio.folder();
    let push_device_entries = |entries: Vec<CatalogEntry>,
                               items: &mut Vec<BrowserItemVm>,
                               next_id: &mut u64,
                               sync: &mut V2SyncState| {
        for entry in entries {
            let CatalogEntryId::FactoryDevice { ref kind, version } = entry.id else {
                continue;
            };
            if !is_browser_visible_device(kind) {
                continue;
            }
            let (section, category, key_prefix) = match entry.category {
                CatalogCategory::Instruments => {
                    ("合成器与乐器", BrowserCategory::Instruments, "inst")
                }
                CatalogCategory::Modulators => ("调制器", BrowserCategory::Effects, "mod"),
                _ => ("效果器", BrowserCategory::Effects, "fx"),
            };
            let id = *next_id;
            let icon_kind = browser_icon_for_device(kind, entry.category);
            let item = BrowserItemVm {
                id,
                entry_key: format!("{key_prefix}:{kind}:{version}"),
                section: section.to_owned(),
                name: entry.name,
                subtitle: entry.subtitle,
                icon_kind,
                selected: selected_browser_id == Some(id),
                category,
            };
            if !purloom_features::sidebar::browser_item_matches(&item, category, &query_lower) {
                continue;
            }
            *next_id += 1;
            if let Some(bid) = suite_browser_ids.get(kind) {
                sync.browser_map.insert(id, bid.clone());
            }
            sync.browser_catalog_map.insert(id, entry.id.clone());
            items.push(item);
        }
    };

    match vm.browser_category {
        BrowserCategory::Devices => {
            for cat in [
                CatalogCategory::Instruments,
                CatalogCategory::Effects,
                CatalogCategory::Modulators,
            ] {
                let entries = studio.catalog_entries("", cat);
                push_device_entries(entries, &mut items, &mut next_id, sync);
            }
        }
        BrowserCategory::Instruments => {
            let entries = studio.catalog_entries("", CatalogCategory::Instruments);
            push_device_entries(entries, &mut items, &mut next_id, sync);
        }
        BrowserCategory::Effects => {
            for cat in [CatalogCategory::Effects, CatalogCategory::Modulators] {
                let entries = studio.catalog_entries("", cat);
                push_device_entries(entries, &mut items, &mut next_id, sync);
            }
        }
        BrowserCategory::Presets => {
            for entry in studio.catalog_entries(query, CatalogCategory::Presets) {
                let id = next_id;
                next_id += 1;
                let (section, entry_key, icon_kind, fallback_kind) = match &entry.id {
                    CatalogEntryId::FactoryPreset {
                        device_kind,
                        preset_name,
                    } => {
                        let cat = factory_device_meta(device_kind).map_or(
                            CatalogCategory::Effects,
                            |m| match m.category {
                                FactoryCategory::Instrument => CatalogCategory::Instruments,
                                FactoryCategory::Modulator => CatalogCategory::Modulators,
                                _ => CatalogCategory::Effects,
                            },
                        );
                        (
                            "工厂预设",
                            format!("preset:{device_kind}:{preset_name}"),
                            browser_icon_for_device(device_kind, cat),
                            Some(device_kind.as_str()),
                        )
                    }
                    CatalogEntryId::UserPreset { path, device_kind } => (
                        "用户预设",
                        format!("preset:user:{}", path.display()),
                        0,
                        (!device_kind.is_empty()).then_some(device_kind.as_str()),
                    ),
                    _ => continue,
                };
                if let Some(bid) = fallback_kind.and_then(|dk| suite_browser_ids.get(dk)) {
                    sync.browser_map.insert(id, bid.clone());
                }
                sync.browser_catalog_map.insert(id, entry.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.to_owned(),
                    name: entry.name,
                    subtitle: entry.subtitle,
                    icon_kind,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Presets,
                });
            }
        }
        BrowserCategory::Samples => {
            let mut asset_by_canon: BTreeMap<PathBuf, purloom_core::AssetId> = BTreeMap::new();
            let mut covered_assets: BTreeSet<purloom_core::AssetId> = BTreeSet::new();
            if let Some(root) = project_folder {
                for asset in studio.project().assets().values() {
                    let full = root.join(&asset.rel_path);
                    let canon = std::fs::canonicalize(&full).unwrap_or(full);
                    asset_by_canon.insert(canon, asset.id);
                }
            }
            for entry in studio.catalog_entries(query, CatalogCategory::Samples) {
                let CatalogEntryId::SampleFile(ref path) = entry.id else {
                    continue;
                };
                let id = next_id;
                next_id += 1;
                let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
                let (catalog_id, entry_key, section) =
                    if let Some(&aid) = asset_by_canon.get(&canon) {
                        covered_assets.insert(aid);
                        sync.browser_map.insert(id, BrowserId::Asset(aid));
                        (
                            CatalogEntryId::ProjectAsset(aid),
                            format!("asset:{}", aid.0),
                            "工程采样",
                        )
                    } else {
                        (
                            entry.id.clone(),
                            format!("sample:{}", path.display()),
                            "采样库",
                        )
                    };
                sync.browser_catalog_map.insert(id, catalog_id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.to_owned(),
                    name: entry.name,
                    subtitle: compact_path_subtitle(path, project_folder),
                    icon_kind: 2,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Samples,
                });
            }
            for asset in studio.project().assets().values() {
                if covered_assets.contains(&asset.id) {
                    continue;
                }
                let stem = file_stem_name(&asset.rel_path);
                if !query_lower.is_empty()
                    && !stem.to_lowercase().contains(&query_lower)
                    && !asset.rel_path.to_lowercase().contains(&query_lower)
                {
                    continue;
                }
                let id = next_id;
                next_id += 1;
                sync.browser_map.insert(id, BrowserId::Asset(asset.id));
                sync.browser_catalog_map
                    .insert(id, CatalogEntryId::ProjectAsset(asset.id));
                items.push(BrowserItemVm {
                    id,
                    entry_key: format!("asset:{}", asset.id.0),
                    section: "工程采样".to_owned(),
                    name: stem,
                    subtitle: asset.rel_path.clone(),
                    icon_kind: 2,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Samples,
                });
            }
        }
        BrowserCategory::Files => {
            if let Some(root) = project_folder {
                let proj_file = root.join("project.purloom");
                let folder_name = root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root.display().to_string());
                if proj_file.is_file()
                    && (query_lower.is_empty()
                        || "project.purloom".contains(&query_lower)
                        || folder_name.to_lowercase().contains(&query_lower))
                {
                    let id = next_id;
                    next_id += 1;
                    sync.browser_catalog_map
                        .insert(id, CatalogEntryId::ProjectFile(proj_file.clone()));
                    items.push(BrowserItemVm {
                        id,
                        entry_key: format!("file:proj:{}", proj_file.display()),
                        section: "工程文件".to_owned(),
                        name: "project.purloom".to_owned(),
                        subtitle: folder_name,
                        icon_kind: 2,
                        selected: selected_browser_id == Some(id),
                        category: BrowserCategory::Files,
                    });
                }
            }
            for entry in studio.catalog_entries(query, CatalogCategory::Files) {
                let id = next_id;
                next_id += 1;
                let (section, entry_key, subtitle, icon_kind) = match &entry.id {
                    CatalogEntryId::MidiFile(path) => (
                        "MIDI 文件",
                        format!("file:midi:{}", path.display()),
                        compact_path_subtitle(path, project_folder),
                        0,
                    ),
                    CatalogEntryId::ProjectFile(path) => (
                        "工程文件",
                        format!("file:proj:{}", path.display()),
                        compact_path_subtitle(path, project_folder),
                        2,
                    ),
                    CatalogEntryId::ProjectAsset(aid) => {
                        sync.browser_map.insert(id, BrowserId::Asset(*aid));
                        (
                            "工程媒体",
                            format!("asset:{}", aid.0),
                            entry.subtitle.clone(),
                            2,
                        )
                    }
                    _ => continue,
                };
                sync.browser_catalog_map.insert(id, entry.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key,
                    section: section.to_owned(),
                    name: entry.name,
                    subtitle,
                    icon_kind,
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Files,
                });
            }
        }
        BrowserCategory::Clips => {
            let project = studio.project();
            for c in &vm.clips {
                if !query_lower.is_empty() && !c.title.to_lowercase().contains(&query_lower) {
                    continue;
                }
                let id = next_id;
                next_id += 1;
                let kind_lbl = match c.kind {
                    ClipKindVm::Midi => "MIDI 片段",
                    ClipKindVm::Audio => "音频片段",
                };
                let track_name = project
                    .track(TrackId(c.track_id))
                    .map_or("Track", |t| t.name.as_str());
                sync.browser_clip_targets.insert(id, c.id);
                items.push(BrowserItemVm {
                    id,
                    entry_key: format!("clip:{}", c.id),
                    section: "工程片段".to_owned(),
                    name: c.title.clone(),
                    subtitle: format!("{kind_lbl} · {track_name}"),
                    icon_kind: if c.kind == ClipKindVm::Midi { 0 } else { 2 },
                    selected: selected_browser_id == Some(id),
                    category: BrowserCategory::Clips,
                });
            }
        }
    }

    let mut grouped = group_browser_items_by_section(items);
    if !grouped.is_empty() && !grouped.iter().any(|i| i.selected) {
        grouped[0].selected = true;
    }
    vm.browser_items = grouped;
}
