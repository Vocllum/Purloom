use std::collections::{BTreeMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use purloom_core::{
    load_suite_from_str, AssetId, AssetStatus, Command, DeviceId, ModuleKind, Project, Tick,
    TrackId, SUITE_KIND,
};
use purloom_devices::factory::TEMPLATES;
use purloom_engine::PluginDescriptor;
use purloom_ui::views::{
    BrowserAction, BrowserCategoryTab, BrowserRow, PreviewButton, PreviewMark, PreviewVolume,
    RowKind,
};

use super::names::{asset_name, display_text, track_name};
use super::plugins::PluginScannerState;
use crate::editor::Applied;
use crate::lifecycle::Generation;
use crate::studio::{
    BrowserEntry, BrowserId, LibraryCategory, LibrarySource, MediaLibraryIndex, PreviewState,
    PreviewVolumeAction, Request, Studio,
};

const PAGE: usize = 40;
const NEEDS_TRACK: &str = "Select a track to put this effect on.";
const NEEDS_PLUGIN_TRACK: &str = "Select a track to host this CLAP plugin.";
const NEEDS_PRESET_DEVICE: &str = "Select a track and device to apply this preset.";
const GONE: &str = "The browser entry no longer exists.";

#[derive(Clone, Debug)]
pub(super) struct BrowserEntryItem {
    pub(super) legacy: Option<BrowserEntry>,
    pub(super) name: String,
    pub(super) detail: String,
    pub(super) kind: RowKind,
    pub(super) status: Option<AssetStatus>,
    pub(super) source: ItemSource,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ItemSource {
    Asset(AssetId),
    FactoryTemplate {
        kind: String,
        version: u32,
        is_effect: bool,
    },
    ExternalPlugin(PluginDescriptor),
    LocalSample(PathBuf),
    LocalMidi(PathBuf),
    UserPreset(PathBuf),
}

impl ItemSource {
    fn key_string(&self) -> String {
        match self {
            Self::Asset(id) => format!("asset:{}", id.0),
            Self::FactoryTemplate { kind, version, .. } => format!("factory:{kind}@{version}"),
            Self::ExternalPlugin(desc) => format!("plugin:{}", desc.stable_id),
            Self::LocalSample(path) => format!("sample:{}", path.display()),
            Self::LocalMidi(path) => format!("midi:{}", path.display()),
            Self::UserPreset(path) => format!("preset:{}", path.display()),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct ChooserItem {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) kind_label: String,
    pub(super) detail: String,
    pub(super) source: ItemSource,
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) open: bool,
    query: String,
    category: BrowserCategoryTab,
    page: usize,
    selected_key: Option<String>,
    selected_in: Option<Generation>,
    library: MediaLibraryIndex,
    extra_roots: Vec<PathBuf>,
    items: Vec<BrowserEntryItem>,
    legacy_entries: Vec<BrowserEntry>,
    more: bool,
    seen: Option<(Generation, u64, String, BrowserCategoryTab, usize, usize)>,
}

pub(super) struct Inserted {
    pub(super) applied: Applied,
    pub(super) track: Option<TrackId>,
}

pub(super) fn ui_category_to_library(cat: BrowserCategoryTab) -> LibraryCategory {
    match cat {
        BrowserCategoryTab::All => LibraryCategory::All,
        BrowserCategoryTab::Instruments => LibraryCategory::Instruments,
        BrowserCategoryTab::Effects => LibraryCategory::Effects,
        BrowserCategoryTab::Plugins => LibraryCategory::Plugins,
        BrowserCategoryTab::Samples => LibraryCategory::Samples,
        BrowserCategoryTab::Midi => LibraryCategory::Midi,
        BrowserCategoryTab::Presets => LibraryCategory::Presets,
    }
}

fn load_factory_suite(kind: &str, version: u32) -> Option<purloom_core::SuiteInit> {
    let tpl = TEMPLATES
        .iter()
        .find(|t| t.kind == kind && t.version == version)?;
    load_suite_from_str(tpl.json).ok().map(|def| def.suite)
}

fn factory_command(track: TrackId, position: usize, kind: &str, version: u32) -> Option<Command> {
    let suite = load_factory_suite(kind, version)?;
    let module_version = TEMPLATES
        .iter()
        .find(|t| t.kind == kind && t.version == version)?
        .version;
    Some(Command::AddSuiteDevice {
        track,
        position,
        kind: ModuleKind::new(SUITE_KIND).ok()?,
        module_version,
        params: BTreeMap::default(),
        inner: suite,
    })
}

fn is_effect_template(kind: &str, version: u32) -> bool {
    load_factory_suite(kind, version).is_some_and(|suite| {
        suite.0.ports.iter().any(|port| {
            port.dir == purloom_core::PortDir::In && port.domain == purloom_core::PortDomain::Audio
        })
    })
}

fn warning(status: Option<&AssetStatus>) -> Option<String> {
    match status? {
        AssetStatus::Ok => None,
        AssetStatus::Missing => Some("File is missing".to_owned()),
        AssetStatus::HashMismatch => Some("File changed since import".to_owned()),
        AssetStatus::Unreadable(_) => Some("File cannot be read".to_owned()),
    }
}

fn preview_bind(generation: Generation, key: &str, stop: Option<u64>) -> u64 {
    let mut hasher = DefaultHasher::new();
    (generation.0, key, stop).hash(&mut hasher);
    hasher.finish()
}

fn preview_button_for_item(
    source: &ItemSource,
    asset_preview: Option<(AssetId, PreviewState)>,
    file_preview: Option<(&Path, PreviewState)>,
    generation: Generation,
    request: Option<u64>,
) -> Option<PreviewButton> {
    match source {
        ItemSource::Asset(asset) => {
            let (mark, stop) = match asset_preview {
                Some((previewed, PreviewState::Loading)) if previewed == *asset => {
                    (PreviewMark::Loading, request)
                }
                Some((previewed, PreviewState::Playing)) if previewed == *asset => {
                    (PreviewMark::Playing, request)
                }
                _ => (PreviewMark::Idle, None),
            };
            Some(PreviewButton {
                mark,
                bind: preview_bind(generation, &format!("a:{}", asset.0), stop),
            })
        }
        ItemSource::LocalSample(path) => {
            let (mark, stop) = match file_preview {
                Some((previewed, PreviewState::Loading)) if previewed == path.as_path() => {
                    (PreviewMark::Loading, request)
                }
                Some((previewed, PreviewState::Playing)) if previewed == path.as_path() => {
                    (PreviewMark::Playing, request)
                }
                _ => (PreviewMark::Idle, None),
            };
            Some(PreviewButton {
                mark,
                bind: preview_bind(generation, &path.to_string_lossy(), stop),
            })
        }
        _ => None,
    }
}

pub(super) fn preview_volume(studio: &Studio) -> Option<PreviewVolume> {
    (!studio.project().assets().is_empty() || studio.preview_file_path().is_some()).then(|| {
        let volume = studio.preview_volume();
        PreviewVolume {
            db: volume.db(),
            muted: volume.muted(),
        }
    })
}

fn failed(text: &str) -> Inserted {
    Inserted {
        applied: Applied {
            message: Some(text.to_owned()),
            ..Applied::default()
        },
        track: None,
    }
}

fn new_track_commands(
    project: &Project,
    item: &BrowserEntryItem,
    track: TrackId,
    start: Tick,
) -> Option<Vec<Command>> {
    let name = track_name(&item.name);
    let add = Command::AddTrack { name };
    match &item.source {
        ItemSource::Asset(asset) => {
            let source = project.assets().get(asset)?;
            let clip = Command::AddClip {
                track,
                asset: *asset,
                start,
                source_offset: 0,
                source_frames: source.frames,
            };
            Some(vec![add, clip])
        }
        ItemSource::FactoryTemplate {
            kind,
            version,
            is_effect: false,
        } => {
            let device = factory_command(track, 0, kind, *version)?;
            Some(vec![add, device])
        }
        _ => None,
    }
}

impl Browser {
    pub(super) fn category(&self) -> BrowserCategoryTab {
        self.category
    }

    pub(super) fn set_category(&mut self, category: BrowserCategoryTab) {
        if self.category != category {
            self.category = category;
            self.page = 0;
            self.seen = None;
        }
    }

    pub(crate) fn add_library_root(&mut self, root: PathBuf) {
        if !self.extra_roots.contains(&root) {
            self.extra_roots.push(root);
            self.seen = None;
        }
    }

    pub(super) fn refresh_library(&mut self, studio: &Studio, plugins: &PluginScannerState) {
        self.seen = None;
        self.refresh(studio, plugins);
    }

    pub(super) fn refresh(&mut self, studio: &Studio, plugins: &PluginScannerState) {
        let verified = plugins.verified();
        let key = (
            studio.generation(),
            studio.edits(),
            self.query.clone(),
            self.category,
            self.page,
            verified.len(),
        );
        if self.seen.as_ref() == Some(&key) {
            return;
        }

        let mut desired_roots: Vec<PathBuf> = self.extra_roots.clone();
        if let Some(folder) = studio.folder() {
            let presets_dir = folder.join("Presets");
            if presets_dir.is_dir() {
                desired_roots.push(presets_dir);
            }
        }
        let existing_roots: Vec<PathBuf> = self.library.roots().to_vec();
        for root in &existing_roots {
            if !desired_roots.contains(root) {
                self.library.remove_root(root);
            }
        }
        for root in desired_roots {
            self.library.add_root(root);
        }
        self.library
            .set_external_plugins(plugins.external_plugin_refs());
        self.library.refresh();

        let descriptor_by_uid: BTreeMap<String, PluginDescriptor> = verified
            .into_iter()
            .map(|d| (d.stable_id.clone(), d))
            .collect();

        let mut collected: Vec<BrowserEntryItem> = Vec::new();
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();
        let trimmed_query = self.query.trim().to_lowercase();

        if self.category == BrowserCategoryTab::All && trimmed_query.is_empty() {
            for tpl in TEMPLATES {
                if let Ok(def) = load_suite_from_str(tpl.json) {
                    let is_effect = def.suite.0.ports.iter().any(|port| {
                        port.dir == purloom_core::PortDir::In
                            && port.domain == purloom_core::PortDomain::Audio
                    });
                    let row_kind = if is_effect {
                        RowKind::Effect
                    } else {
                        RowKind::Instrument
                    };
                    let legacy_id = if is_effect {
                        BrowserId::FactoryEffect {
                            kind: tpl.kind.to_owned(),
                            version: tpl.version,
                        }
                    } else {
                        BrowserId::FactorySuite {
                            kind: tpl.kind.to_owned(),
                            version: tpl.version,
                        }
                    };
                    let detail = if is_effect {
                        "Factory Effect".to_owned()
                    } else {
                        "Factory Instrument".to_owned()
                    };
                    collected.push(BrowserEntryItem {
                        legacy: Some(BrowserEntry {
                            id: legacy_id,
                            name: def.name.clone(),
                            detail: detail.clone(),
                            status: None,
                        }),
                        name: def.name,
                        detail,
                        kind: row_kind,
                        status: None,
                        source: ItemSource::FactoryTemplate {
                            kind: tpl.kind.to_owned(),
                            version: tpl.version,
                            is_effect,
                        },
                    });
                }
            }
            for asset in studio.project().assets().values() {
                let name = asset_name(&asset.rel_path);
                let detail = display_text(&asset.rel_path);
                if let Some(folder) = studio.folder() {
                    let full = folder.join(&asset.rel_path);
                    if let Ok(canon) = std::fs::canonicalize(&full) {
                        seen_paths.insert(canon);
                    }
                    seen_paths.insert(full);
                }
                let legacy = BrowserEntry {
                    id: BrowserId::Asset(asset.id),
                    name: name.clone(),
                    detail: detail.clone(),
                    status: studio.statuses().get(&asset.id).cloned(),
                };
                collected.push(BrowserEntryItem {
                    legacy: Some(legacy),
                    name,
                    detail,
                    kind: RowKind::Audio,
                    status: studio.statuses().get(&asset.id).cloned(),
                    source: ItemSource::Asset(asset.id),
                });
            }
            for entry in self.library.search("", LibraryCategory::All) {
                match entry.source {
                    LibrarySource::FactoryTemplate { .. } => {}
                    LibrarySource::ExternalPlugin { uid, path } => {
                        if let Some(desc) = descriptor_by_uid.get(&uid) {
                            collected.push(BrowserEntryItem {
                                legacy: None,
                                name: entry.display_name,
                                detail: format!("CLAP · {} ({})", desc.vendor, path.display()),
                                kind: RowKind::Plugin,
                                status: None,
                                source: ItemSource::ExternalPlugin(desc.clone()),
                            });
                        }
                    }
                    LibrarySource::UserPreset(path) => {
                        collected.push(BrowserEntryItem {
                            legacy: None,
                            name: entry.display_name,
                            detail: display_text(&path.to_string_lossy()),
                            kind: RowKind::Preset,
                            status: None,
                            source: ItemSource::UserPreset(path),
                        });
                    }
                    LibrarySource::LocalFile(path) => {
                        if entry.category == LibraryCategory::Samples {
                            if seen_paths.contains(&path) {
                                continue;
                            }
                            collected.push(BrowserEntryItem {
                                legacy: None,
                                name: entry.display_name,
                                detail: display_text(&path.to_string_lossy()),
                                kind: RowKind::Audio,
                                status: None,
                                source: ItemSource::LocalSample(path),
                            });
                        } else if entry.category == LibraryCategory::Midi {
                            collected.push(BrowserEntryItem {
                                legacy: None,
                                name: entry.display_name,
                                detail: display_text(&path.to_string_lossy()),
                                kind: RowKind::Midi,
                                status: None,
                                source: ItemSource::LocalMidi(path),
                            });
                        }
                    }
                }
            }
        } else {
            let lib_entries = self
                .library
                .search(&self.query, ui_category_to_library(self.category));
            for entry in lib_entries {
                match entry.source {
                    LibrarySource::FactoryTemplate { kind, version } => {
                        let is_effect = is_effect_template(&kind, version);
                        let row_kind = if is_effect {
                            RowKind::Effect
                        } else {
                            RowKind::Instrument
                        };
                        let legacy_id = if is_effect {
                            BrowserId::FactoryEffect {
                                kind: kind.clone(),
                                version,
                            }
                        } else {
                            BrowserId::FactorySuite {
                                kind: kind.clone(),
                                version,
                            }
                        };
                        let detail = if is_effect {
                            "Factory Effect".to_owned()
                        } else {
                            "Factory Instrument".to_owned()
                        };
                        collected.push(BrowserEntryItem {
                            legacy: Some(BrowserEntry {
                                id: legacy_id,
                                name: entry.display_name.clone(),
                                detail: detail.clone(),
                                status: None,
                            }),
                            name: entry.display_name,
                            detail,
                            kind: row_kind,
                            status: None,
                            source: ItemSource::FactoryTemplate {
                                kind,
                                version,
                                is_effect,
                            },
                        });
                    }
                    LibrarySource::ExternalPlugin { uid, path } => {
                        if let Some(desc) = descriptor_by_uid.get(&uid) {
                            collected.push(BrowserEntryItem {
                                legacy: None,
                                name: entry.display_name,
                                detail: format!("CLAP · {} ({})", desc.vendor, path.display()),
                                kind: RowKind::Plugin,
                                status: None,
                                source: ItemSource::ExternalPlugin(desc.clone()),
                            });
                        }
                    }
                    LibrarySource::UserPreset(path) => {
                        collected.push(BrowserEntryItem {
                            legacy: None,
                            name: entry.display_name,
                            detail: display_text(&path.to_string_lossy()),
                            kind: RowKind::Preset,
                            status: None,
                            source: ItemSource::UserPreset(path),
                        });
                    }
                    LibrarySource::LocalFile(path) => {
                        if entry.category == LibraryCategory::Samples {
                            collected.push(BrowserEntryItem {
                                legacy: None,
                                name: entry.display_name,
                                detail: display_text(&path.to_string_lossy()),
                                kind: RowKind::Audio,
                                status: None,
                                source: ItemSource::LocalSample(path),
                            });
                        } else if entry.category == LibraryCategory::Midi {
                            collected.push(BrowserEntryItem {
                                legacy: None,
                                name: entry.display_name,
                                detail: display_text(&path.to_string_lossy()),
                                kind: RowKind::Midi,
                                status: None,
                                source: ItemSource::LocalMidi(path),
                            });
                        }
                    }
                }
            }
            if matches!(
                self.category,
                BrowserCategoryTab::All | BrowserCategoryTab::Samples
            ) {
                for asset in studio.project().assets().values() {
                    let name = asset_name(&asset.rel_path);
                    let detail = display_text(&asset.rel_path);
                    if !trimmed_query.is_empty()
                        && !name.to_lowercase().contains(&trimmed_query)
                        && !detail.to_lowercase().contains(&trimmed_query)
                    {
                        continue;
                    }
                    let legacy = BrowserEntry {
                        id: BrowserId::Asset(asset.id),
                        name: name.clone(),
                        detail: detail.clone(),
                        status: studio.statuses().get(&asset.id).cloned(),
                    };
                    collected.push(BrowserEntryItem {
                        legacy: Some(legacy),
                        name,
                        detail,
                        kind: RowKind::Audio,
                        status: studio.statuses().get(&asset.id).cloned(),
                        source: ItemSource::Asset(asset.id),
                    });
                }
            }
        }

        let offset = self.page * PAGE;
        let mut page_items: Vec<BrowserEntryItem> =
            collected.into_iter().skip(offset).take(PAGE + 1).collect();
        self.more = page_items.len() > PAGE;
        page_items.truncate(PAGE);
        if self.selected_key.as_ref().is_some_and(|sel| {
            !page_items
                .iter()
                .any(|item| &item.source.key_string() == sel)
        }) {
            self.selected_key = None;
        }
        self.legacy_entries = page_items
            .iter()
            .filter_map(|item| item.legacy.clone())
            .collect();
        self.items = page_items;
        self.seen = Some(key);
    }

    pub(super) fn rows(
        &self,
        asset_preview: Option<(AssetId, PreviewState)>,
        file_preview: Option<(&Path, PreviewState)>,
        generation: Generation,
        request: Option<u64>,
    ) -> Vec<BrowserRow> {
        self.items
            .iter()
            .map(|item| {
                let key = item.source.key_string();
                BrowserRow {
                    name: display_text(&item.name),
                    detail: display_text(&item.detail),
                    kind: item.kind,
                    warning: warning(item.status.as_ref()),
                    selected: self.selected_key.as_ref() == Some(&key),
                    preview: preview_button_for_item(
                        &item.source,
                        asset_preview,
                        file_preview,
                        generation,
                        request,
                    ),
                }
            })
            .collect()
    }

    pub(super) fn entries(&self) -> &[BrowserEntry] {
        &self.legacy_entries
    }

    pub(super) fn item_at(&self, index: usize) -> Option<&BrowserEntryItem> {
        self.items.get(index)
    }

    pub(super) fn has_local_sample(&self, path: &Path) -> bool {
        self.items
            .iter()
            .any(|item| matches!(&item.source, ItemSource::LocalSample(p) if p.as_path() == path))
    }

    pub(super) fn has_earlier(&self) -> bool {
        self.page > 0
    }

    pub(super) fn has_later(&self) -> bool {
        self.more
    }

    pub(super) fn chosen(&self) -> Option<&BrowserEntry> {
        let key = self.selected_key.as_ref()?;
        self.items
            .iter()
            .find(|item| &item.source.key_string() == key)
            .and_then(|item| item.legacy.as_ref())
    }

    pub(super) fn chosen_item(&self) -> Option<&BrowserEntryItem> {
        let key = self.selected_key.as_ref()?;
        self.items
            .iter()
            .find(|item| &item.source.key_string() == key)
    }

    pub(super) fn replacement_selection(&self, generation: Generation) -> Option<&BrowserId> {
        if !self.open || self.selected_in != Some(generation) {
            return None;
        }
        match &self.chosen()?.id {
            BrowserId::Asset(_) => None,
            id => Some(id),
        }
    }

    fn select(&mut self, index: usize) {
        self.selected_key = self.items.get(index).map(|item| item.source.key_string());
        self.selected_in = self.seen.as_ref().map(|key| key.0);
    }

    pub(super) fn chosen_asset(&self) -> Option<AssetId> {
        match self.chosen_item()?.source {
            ItemSource::Asset(id) => Some(id),
            _ => None,
        }
    }

    pub(super) fn can_insert(&self, track: Option<TrackId>) -> bool {
        self.chosen_item().is_some_and(|item| match &item.source {
            ItemSource::FactoryTemplate { is_effect, .. } => track.is_some() || !*is_effect,
            ItemSource::ExternalPlugin(_) | ItemSource::UserPreset(_) => track.is_some(),
            ItemSource::Asset(_) | ItemSource::LocalSample(_) | ItemSource::LocalMidi(_) => true,
        })
    }

    pub(super) fn target_text(&self, track: Option<(TrackId, &str)>) -> String {
        match (self.chosen_item().map(|item| &item.source), track) {
            (
                Some(ItemSource::FactoryTemplate {
                    is_effect: true, ..
                }),
                None,
            ) => NEEDS_TRACK.to_owned(),
            (Some(ItemSource::ExternalPlugin(_)), None) => NEEDS_PLUGIN_TRACK.to_owned(),
            (Some(ItemSource::UserPreset(_)), None) => NEEDS_PRESET_DEVICE.to_owned(),
            (_, Some((_, name))) => format!("Insert into {name}"),
            (_, None) => "Insert into a new track".to_owned(),
        }
    }

    pub(super) fn act(&mut self, action: BrowserAction, studio: &mut Studio) -> Option<usize> {
        match action {
            BrowserAction::Query(text) => {
                self.query = text;
                self.page = 0;
                None
            }
            BrowserAction::SelectCategory(category) => {
                self.set_category(category);
                None
            }
            BrowserAction::Pick(index) => {
                self.select(index);
                None
            }
            BrowserAction::Insert(index) => {
                self.select(index);
                self.selected_key.as_ref().map(|_| index)
            }
            BrowserAction::Earlier => {
                self.page = self.page.saturating_sub(1);
                None
            }
            BrowserAction::Later => {
                self.page += usize::from(self.more);
                None
            }
            BrowserAction::Ask { .. }
            | BrowserAction::SuiteFile
            | BrowserAction::ScanClapPlugins
            | BrowserAction::SaveSelectedDevicePreset
            | BrowserAction::Preview(_)
            | BrowserAction::StopPreview => None,
            BrowserAction::SetPreviewVolume(db) => {
                studio.adjust_preview_volume(PreviewVolumeAction::SetDb(db));
                None
            }
            BrowserAction::ToggleMutePreview => {
                studio.adjust_preview_volume(PreviewVolumeAction::ToggleMute);
                None
            }
            BrowserAction::ResetPreviewVolume => {
                studio.adjust_preview_volume(PreviewVolumeAction::Reset);
                None
            }
            BrowserAction::UseSample(index) => {
                self.select(index);
                None
            }
        }
    }

    pub(super) fn insert(
        &self,
        studio: &mut Studio,
        index: usize,
        track: Option<TrackId>,
        active_device: Option<DeviceId>,
        start: Tick,
    ) -> Inserted {
        let Some(item) = self.items.get(index) else {
            return failed(GONE);
        };
        insert_item_source(studio, item, track, active_device, start)
    }

    pub(super) fn chooser_items(&self, plugins: &PluginScannerState) -> Vec<ChooserItem> {
        let mut out = Vec::new();
        for entry in self.library.search("", LibraryCategory::All) {
            if let LibrarySource::FactoryTemplate { kind, version } = entry.source {
                let is_effect = is_effect_template(&kind, version);
                out.push(ChooserItem {
                    id: entry.id,
                    name: entry.display_name,
                    kind_label: if is_effect {
                        "Effect".to_owned()
                    } else {
                        "Instrument".to_owned()
                    },
                    detail: format!("Factory · {kind}"),
                    source: ItemSource::FactoryTemplate {
                        kind,
                        version,
                        is_effect,
                    },
                });
            }
        }
        for desc in plugins.verified() {
            out.push(ChooserItem {
                id: format!("clap:{}", desc.stable_id),
                name: desc.name.clone(),
                kind_label: "CLAP".to_owned(),
                detail: format!("{} · {}", desc.vendor, desc.version),
                source: ItemSource::ExternalPlugin(desc),
            });
        }
        for entry in self.library.search("", LibraryCategory::Presets) {
            if let LibrarySource::UserPreset(path) = entry.source {
                out.push(ChooserItem {
                    id: entry.id,
                    name: entry.display_name,
                    kind_label: "Preset".to_owned(),
                    detail: display_text(&path.to_string_lossy()),
                    source: ItemSource::UserPreset(path),
                });
            }
        }
        out
    }
}

pub(super) fn insert_item_source(
    studio: &mut Studio,
    item: &BrowserEntryItem,
    track: Option<TrackId>,
    active_device: Option<DeviceId>,
    start: Tick,
) -> Inserted {
    if let Some(track_id) = track {
        let pos = studio
            .project()
            .tracks()
            .iter()
            .find(|t| t.id == track_id)
            .map_or(0, |t| t.devices.len());
        match &item.source {
            ItemSource::Asset(asset) => {
                let applied =
                    studio.insert_browser_entry(&BrowserId::Asset(*asset), track_id, start);
                return Inserted {
                    applied,
                    track: None,
                };
            }
            ItemSource::FactoryTemplate { kind, version, .. } => {
                let applied = match factory_command(track_id, pos, kind, *version) {
                    Some(cmd) => studio.commit(cmd),
                    None => Applied::failed(&GONE),
                };
                return Inserted {
                    applied,
                    track: None,
                };
            }
            ItemSource::ExternalPlugin(desc) => {
                let slot_id = studio.project().next_id();
                let applied = match studio.insert_external_plugin(slot_id, track_id, desc.clone()) {
                    Ok(fence) => Applied {
                        message: Some(format!(
                            "Loaded CLAP plugin '{}' (worker gen {}).",
                            desc.name, fence.worker_generation.0
                        )),
                        ..Applied::default()
                    },
                    Err(err) => Applied::failed(&err.to_string()),
                };
                return Inserted {
                    applied,
                    track: None,
                };
            }
            ItemSource::UserPreset(path) => {
                let target_device = active_device.or_else(|| {
                    studio
                        .project()
                        .tracks()
                        .iter()
                        .find(|t| t.id == track_id)
                        .and_then(|t| t.devices.first().map(|d| d.id))
                });
                let applied = match target_device {
                    Some(device_id) => match studio.load_device_preset(track_id, device_id, path) {
                        Ok(preset) => Applied {
                            message: Some(format!("Applied preset '{}'.", preset.name)),
                            ..Applied::default()
                        },
                        Err(err) => Applied::failed(&err.to_string()),
                    },
                    None => Applied::failed(&NEEDS_PRESET_DEVICE),
                };
                return Inserted {
                    applied,
                    track: None,
                };
            }
            ItemSource::LocalSample(path) => {
                let applied = studio.request(Request::Import {
                    files: vec![path.clone()],
                });
                return Inserted {
                    applied,
                    track: None,
                };
            }
            ItemSource::LocalMidi(path) => {
                return failed(&format!(
                    "MIDI file indexed: {} (drop or create note clip on track)",
                    path.display()
                ));
            }
        }
    }

    if let ItemSource::LocalSample(path) = &item.source {
        let applied = studio.request(Request::Import {
            files: vec![path.clone()],
        });
        return Inserted {
            applied,
            track: None,
        };
    }

    let created = TrackId(studio.project().next_id());
    let Some(commands) = new_track_commands(studio.project(), item, created, start) else {
        let msg = match &item.source {
            ItemSource::FactoryTemplate {
                is_effect: true, ..
            } => NEEDS_TRACK,
            ItemSource::ExternalPlugin(_) => NEEDS_PLUGIN_TRACK,
            ItemSource::UserPreset(_) => NEEDS_PRESET_DEVICE,
            _ => GONE,
        };
        return failed(msg);
    };
    let applied = studio.commit(Command::Batch(commands));
    let track = applied.changed.then_some(created);
    Inserted { applied, track }
}

pub(super) fn insert_chooser_item(
    studio: &mut Studio,
    item: &ChooserItem,
    track: TrackId,
    active_device: Option<DeviceId>,
) -> Applied {
    let entry = BrowserEntryItem {
        legacy: None,
        name: item.name.clone(),
        detail: item.detail.clone(),
        kind: RowKind::Instrument,
        status: None,
        source: item.source.clone(),
    };
    insert_item_source(studio, &entry, Some(track), active_device, Tick(0)).applied
}

impl super::Workbench {
    pub fn add_library_root(&mut self, root: PathBuf) {
        self.browser.add_library_root(root);
        self.browser.refresh_library(&self.studio, &self.plugins);
        self.frame_state.touched += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_is_bound_to_project_asset_action_and_request() {
        let (a, b) = (ItemSource::Asset(AssetId(1)), ItemSource::Asset(AssetId(2)));
        let generation = Generation(1);
        let idle = |src: &ItemSource, gen: Generation| {
            preview_button_for_item(src, None, None, gen, None).unwrap()
        };
        let sounding = |src: &ItemSource, state: PreviewState, req: u64| {
            let playing = Some((AssetId(1), state));
            preview_button_for_item(src, playing, None, Generation(1), Some(req)).unwrap()
        };
        assert_eq!(idle(&a, generation), idle(&a, generation));
        assert_ne!(idle(&a, generation).bind, idle(&b, generation).bind);
        assert_ne!(idle(&a, generation).bind, idle(&a, Generation(2)).bind);

        let stop = sounding(&a, PreviewState::Playing, 7);
        assert_eq!(stop.mark, PreviewMark::Playing);
        assert_ne!(stop.bind, idle(&a, generation).bind);
        assert_ne!(stop.bind, sounding(&a, PreviewState::Playing, 8).bind);
        assert_eq!(stop.bind, sounding(&a, PreviewState::Loading, 7).bind);
        assert_eq!(
            sounding(&b, PreviewState::Playing, 7).mark,
            PreviewMark::Idle
        );

        let factory = ItemSource::FactoryTemplate {
            kind: "purloom.gain".to_owned(),
            version: 1,
            is_effect: true,
        };
        assert_eq!(
            preview_button_for_item(&factory, None, None, generation, None),
            None
        );
    }

    #[test]
    fn library_indexes_all_14_factory_templates() {
        let index = MediaLibraryIndex::new();
        let entries = index.search("", LibraryCategory::All);
        let templates = entries
            .iter()
            .filter(|e| matches!(e.source, LibrarySource::FactoryTemplate { .. }))
            .count();
        assert_eq!(templates, TEMPLATES.len());
        assert_eq!(templates, 14);
    }
}
