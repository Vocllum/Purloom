use std::path::PathBuf;
use std::sync::OnceLock;

use purloom_core::{
    AssetId, AssetStatus, Command, DeviceId, ModuleKind, NewNote, ParamKey, PortDir, PortDomain,
    SuiteDef, Tick, TrackId, MAX_TIME, SUITE_KIND,
};
use purloom_devices::{
    all_factory_device_meta, factory_device_meta, factory_presets, resolve_preset_params,
    FactoryCategory, ModuleDescription,
};
use purloom_engine::factory_definitions;

use super::interchange::import_project_smf;
use super::library::{
    read_and_validate_preset_file, DevicePreset, LibraryCategory, LibraryError, LibrarySource,
    RefreshStats,
};
use super::{refused, Input, Studio};
use crate::editor::Applied;
use crate::legacy_domain::{asset_name, display_text};
use crate::lifecycle::ImportDestination;

pub(super) use crate::device_params::registry;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BrowserId {
    Asset(AssetId),
    FactorySuite { kind: String, version: u32 },
    FactoryEffect { kind: String, version: u32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserEntry {
    pub id: BrowserId,
    pub name: String,
    pub detail: String,
    pub status: Option<AssetStatus>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CatalogCategory {
    All,
    Instruments,
    Effects,
    Modulators,
    Presets,
    Samples,
    Files,
    Midi,
    ProjectAssets,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CatalogEntryId {
    FactoryDevice {
        kind: String,
        version: u32,
    },
    FactoryPreset {
        device_kind: String,
        preset_name: String,
    },
    UserPreset {
        path: PathBuf,
        device_kind: String,
    },
    SampleFile(PathBuf),
    MidiFile(PathBuf),
    ProjectFile(PathBuf),
    ProjectAsset(AssetId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogEntry {
    pub id: CatalogEntryId,
    pub name: String,
    pub category: CatalogCategory,
    pub subtitle: String,
    pub status: Option<AssetStatus>,
}

fn suites() -> &'static [SuiteDef] {
    static SUITES: OnceLock<Vec<SuiteDef>> = OnceLock::new();
    SUITES.get_or_init(|| factory_definitions().filter_map(Result::ok).collect())
}

fn is_effect(def: &SuiteDef) -> bool {
    def.suite
        .0
        .ports
        .iter()
        .any(|port| port.dir == PortDir::In && port.domain == PortDomain::Audio)
}

pub(super) fn suite(id: &BrowserId) -> Option<&'static SuiteDef> {
    let (kind, version, effect) = match id {
        BrowserId::FactorySuite { kind, version } => (kind, version, false),
        BrowserId::FactoryEffect { kind, version } => (kind, version, true),
        BrowserId::Asset(_) => return None,
    };
    suites()
        .iter()
        .find(|def| def.kind == *kind && def.suite_version == *version && is_effect(def) == effect)
}

fn factory_entry(def: &SuiteDef) -> BrowserEntry {
    let kind = def.kind.clone();
    let version = def.suite_version;
    let (id, detail) = if is_effect(def) {
        (BrowserId::FactoryEffect { kind, version }, "Factory effect")
    } else {
        (BrowserId::FactorySuite { kind, version }, "Factory suite")
    };
    BrowserEntry {
        id,
        name: display_text(&def.name),
        detail: detail.to_owned(),
        status: None,
    }
}

impl Studio {
    #[allow(dead_code)]
    pub(crate) fn ask_factory_catalogue() -> (&'static str, &'static str) {
        static CATALOGUE: OnceLock<(String, String)> = OnceLock::new();
        let (devices, presets) = CATALOGUE.get_or_init(|| {
            let devices = suites()
                .iter()
                .map(|def| display_text(&def.name))
                .collect::<Vec<_>>()
                .join(", ");
            let presets = suites()
                .iter()
                .flat_map(|def| &def.suite.0.presets)
                .map(|preset| display_text(&preset.name))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(", ");
            (devices, presets)
        });
        (devices, presets)
    }

    pub fn browser_entries(&self, query: &str) -> Vec<BrowserEntry> {
        self.browser_entries_page(query, 0, 256)
    }

    pub fn browser_entries_page(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Vec<BrowserEntry> {
        let query = query.trim().to_lowercase();
        let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
        let factory = suites()
            .iter()
            .filter(|def| matches(&def.name) || matches(&def.kind))
            .map(factory_entry);
        let assets = self
            .project
            .assets()
            .values()
            .filter(|asset| matches(&asset.rel_path))
            .map(|asset| BrowserEntry {
                id: BrowserId::Asset(asset.id),
                name: asset_name(&asset.rel_path),
                detail: display_text(&asset.rel_path),
                status: self.statuses.get(&asset.id).cloned(),
            });
        factory.chain(assets).skip(offset).take(limit).collect()
    }

    pub fn insert_browser_entry(&mut self, id: &BrowserId, track: TrackId, start: Tick) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(owner) = self
            .project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Applied::failed(&purloom_core::Error::MissingTrack(track));
        };
        let position = owner.devices.len();
        let Some(command) = (match id {
            BrowserId::Asset(asset) => {
                self.project
                    .assets()
                    .get(asset)
                    .map(|source| Command::AddClip {
                        track,
                        asset: *asset,
                        start,
                        source_offset: 0,
                        source_frames: source.frames,
                    })
            }
            BrowserId::FactorySuite { .. } | BrowserId::FactoryEffect { .. } => {
                suite(id).and_then(|def| {
                    Some(Command::AddSuiteDevice {
                        track,
                        position,
                        kind: ModuleKind::new(SUITE_KIND).ok()?,
                        module_version: def.suite_version,
                        params: Default::default(),
                        inner: def.suite.clone(),
                    })
                })
            }
        }) else {
            return Applied::failed(&"the browser entry no longer exists");
        };
        self.commit(command)
    }

    pub fn insert_factory_device(
        &mut self,
        kind: &str,
        track: TrackId,
        position: Option<usize>,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(owner) = self
            .project
            .tracks()
            .iter()
            .find(|candidate| candidate.id == track)
        else {
            return Applied::failed(&purloom_core::Error::MissingTrack(track));
        };
        let pos = position
            .unwrap_or(owner.devices.len())
            .min(owner.devices.len());
        if let Some(result) = purloom_engine::factory_def(kind, 1) {
            let def = match result {
                Ok(def) => def,
                Err(error) => return Applied::failed(&error),
            };
            let module_kind = match ModuleKind::new(SUITE_KIND) {
                Ok(kind) => kind,
                Err(error) => return Applied::failed(&error),
            };
            return self.commit(Command::AddSuiteDevice {
                track,
                position: pos,
                kind: module_kind,
                module_version: def.suite_version,
                params: Default::default(),
                inner: def.suite,
            });
        }
        if let Some(desc) = self.graph_module(kind, 1) {
            let module_kind = match ModuleKind::new(desc.kind) {
                Ok(kind) => kind,
                Err(error) => return Applied::failed(&error),
            };
            return self.commit(Command::AddDevice {
                track,
                position: pos,
                kind: module_kind,
                module_version: desc.version,
                enabled: true,
                params: Default::default(),
            });
        }
        Applied::failed(&format_args!("unknown factory device {kind}"))
    }

    pub fn insert_factory_suite_node(&mut self, id: &BrowserId, owner: DeviceId) -> Applied {
        let Some(def) = suite(id) else {
            return Applied::failed(&"the factory suite no longer exists");
        };
        match ModuleKind::new(SUITE_KIND) {
            Ok(kind) => self.commit(Command::AddNode {
                owner,
                kind,
                module_version: def.suite_version,
                params: Default::default(),
                inner: Some(def.suite.clone()),
            }),
            Err(error) => Applied::failed(&error),
        }
    }

    pub fn graph_modules(&self, query: &str) -> Vec<&'static ModuleDescription> {
        let query = query.trim().to_lowercase();
        registry()
            .modules()
            .iter()
            .map(|def| &def.description)
            .filter(|description| description.kind.to_lowercase().contains(&query))
            .collect()
    }

    pub fn graph_module(&self, kind: &str, version: u32) -> Option<&'static ModuleDescription> {
        registry().module(kind, version).map(|def| &def.description)
    }

    pub fn insert_module_node(&mut self, owner: DeviceId, kind: &str, version: u32) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(description) = self.graph_module(kind, version) else {
            return Applied::failed(&format_args!("unknown graph module {kind}@{version}"));
        };
        match ModuleKind::new(description.kind) {
            Ok(kind) => self.commit(Command::AddNode {
                owner,
                kind,
                module_version: description.version,
                params: Default::default(),
                inner: None,
            }),
            Err(error) => Applied::failed(&error),
        }
    }

    pub(super) fn seed_library_roots(&mut self) {
        if let Some(folder) = self.folder.clone() {
            for sub in ["Presets", "media"] {
                let path = folder.join(sub);
                if path.is_dir() {
                    self.library.add_root(path);
                }
            }
            self.library.refresh();
        }
    }

    pub fn add_library_root(&mut self, root: impl Into<PathBuf>) -> RefreshStats {
        self.library.add_root(root);
        self.library.refresh()
    }

    pub fn refresh_library(&mut self) -> RefreshStats {
        self.library.refresh()
    }

    pub fn catalog_entries(&self, query: &str, category: CatalogCategory) -> Vec<CatalogEntry> {
        let q = query.trim().to_lowercase();
        let matches = |a: &str, b: &str| {
            q.is_empty() || a.to_lowercase().contains(&q) || b.to_lowercase().contains(&q)
        };
        let mut out = Vec::new();

        let include_devices = matches!(
            category,
            CatalogCategory::All
                | CatalogCategory::Instruments
                | CatalogCategory::Effects
                | CatalogCategory::Modulators
        );
        if include_devices {
            for meta in all_factory_device_meta() {
                let entry_cat = match meta.category {
                    FactoryCategory::Instrument => CatalogCategory::Instruments,
                    FactoryCategory::Effect => CatalogCategory::Effects,
                    FactoryCategory::Modulator | FactoryCategory::Utility => {
                        CatalogCategory::Modulators
                    }
                };
                if category != CatalogCategory::All && entry_cat != category {
                    continue;
                }
                if matches(meta.name, meta.kind) || matches(meta.subtitle, meta.short_tag) {
                    out.push(CatalogEntry {
                        id: CatalogEntryId::FactoryDevice {
                            kind: meta.kind.to_owned(),
                            version: meta.version,
                        },
                        name: meta.name.to_owned(),
                        category: entry_cat,
                        subtitle: meta.subtitle.to_owned(),
                        status: None,
                    });
                }
            }
        }

        if matches!(category, CatalogCategory::All | CatalogCategory::Presets) {
            for meta in all_factory_device_meta() {
                for preset in factory_presets(meta.kind) {
                    if matches(&preset.name, meta.name) || matches(&preset.name, meta.kind) {
                        out.push(CatalogEntry {
                            id: CatalogEntryId::FactoryPreset {
                                device_kind: meta.kind.to_owned(),
                                preset_name: preset.name,
                            },
                            name: String::new(),
                            category: CatalogCategory::Presets,
                            subtitle: format!("{} · Factory", meta.name),
                            status: None,
                        });
                        if let Some(last) = out.last_mut() {
                            if let CatalogEntryId::FactoryPreset { preset_name, .. } = &last.id {
                                last.name = preset_name.clone();
                            }
                        }
                    }
                }
            }
            for entry in self.library.search(query, LibraryCategory::Presets) {
                if let LibrarySource::UserPreset(path) = entry.source {
                    let device_kind = std::fs::read(&path)
                        .ok()
                        .and_then(|bytes| serde_json::from_slice::<DevicePreset>(&bytes).ok())
                        .map(|p| p.device_kind)
                        .unwrap_or_default();
                    let dev_name = factory_device_meta(&device_kind)
                        .map(|m| m.name.to_owned())
                        .unwrap_or_else(|| display_text(&device_kind));
                    out.push(CatalogEntry {
                        id: CatalogEntryId::UserPreset { path, device_kind },
                        name: entry.display_name,
                        category: CatalogCategory::Presets,
                        subtitle: if dev_name.is_empty() {
                            "User Preset".to_owned()
                        } else {
                            format!("{dev_name} · User")
                        },
                        status: None,
                    });
                }
            }
        }

        if matches!(category, CatalogCategory::All | CatalogCategory::Samples) {
            for entry in self.library.search(query, LibraryCategory::Samples) {
                if let LibrarySource::LocalFile(path) = entry.source {
                    out.push(CatalogEntry {
                        id: CatalogEntryId::SampleFile(path.clone()),
                        name: entry.display_name,
                        category: CatalogCategory::Samples,
                        subtitle: path.display().to_string(),
                        status: None,
                    });
                }
            }
        }

        if matches!(
            category,
            CatalogCategory::All | CatalogCategory::Midi | CatalogCategory::Files
        ) {
            for entry in self.library.search(query, LibraryCategory::Midi) {
                if let LibrarySource::LocalFile(path) = entry.source {
                    out.push(CatalogEntry {
                        id: CatalogEntryId::MidiFile(path.clone()),
                        name: entry.display_name,
                        category: CatalogCategory::Midi,
                        subtitle: path.display().to_string(),
                        status: None,
                    });
                }
            }
        }

        if matches!(category, CatalogCategory::All | CatalogCategory::Files) {
            for entry in self.library.search(query, LibraryCategory::Projects) {
                if let LibrarySource::LocalFile(path) = entry.source {
                    out.push(CatalogEntry {
                        id: CatalogEntryId::ProjectFile(path.clone()),
                        name: entry.display_name,
                        category: CatalogCategory::Files,
                        subtitle: path.display().to_string(),
                        status: None,
                    });
                }
            }
        }

        if matches!(
            category,
            CatalogCategory::All | CatalogCategory::ProjectAssets | CatalogCategory::Files
        ) {
            for asset in self.project.assets().values() {
                let name = asset_name(&asset.rel_path);
                if matches(&name, &asset.rel_path) {
                    out.push(CatalogEntry {
                        id: CatalogEntryId::ProjectAsset(asset.id),
                        name,
                        category: CatalogCategory::ProjectAssets,
                        subtitle: display_text(&asset.rel_path),
                        status: self.statuses.get(&asset.id).cloned(),
                    });
                }
            }
        }

        out
    }

    fn insert_device_with_preset_params(
        &mut self,
        track: TrackId,
        position: usize,
        device_kind: &str,
        preset_name: String,
        params: std::collections::BTreeMap<String, f32>,
    ) -> Applied {
        let predicted_dev = DeviceId(self.project.next_id());
        let mut commands = Vec::with_capacity(1 + params.len());

        if let Some(result) = purloom_engine::factory_def(device_kind, 1) {
            let def = match result {
                Ok(def) => def,
                Err(error) => return Applied::failed(&error),
            };
            let module_kind = match ModuleKind::new(SUITE_KIND) {
                Ok(kind) => kind,
                Err(error) => return Applied::failed(&error),
            };
            for (key_str, &val) in &params {
                if !def
                    .suite
                    .0
                    .exposed
                    .iter()
                    .any(|e| e.key.as_str() == key_str)
                {
                    return Applied::failed(&LibraryError::UnknownParameter {
                        device_kind: device_kind.to_owned(),
                        key: key_str.clone(),
                    });
                }
                if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                    return Applied::failed(&LibraryError::InvalidParameterValue {
                        key: key_str.clone(),
                        value: val,
                    });
                }
            }
            commands.push(Command::AddSuiteDevice {
                track,
                position,
                kind: module_kind,
                module_version: def.suite_version,
                params: Default::default(),
                inner: def.suite,
            });
        } else if let Some(desc) = self.graph_module(device_kind, 1) {
            let module_kind = match ModuleKind::new(desc.kind) {
                Ok(kind) => kind,
                Err(error) => return Applied::failed(&error),
            };
            for (key_str, &val) in &params {
                if desc.params.get(key_str).is_none() {
                    return Applied::failed(&LibraryError::UnknownParameter {
                        device_kind: device_kind.to_owned(),
                        key: key_str.clone(),
                    });
                }
                if !val.is_finite() || !(0.0..=1.0).contains(&val) {
                    return Applied::failed(&LibraryError::InvalidParameterValue {
                        key: key_str.clone(),
                        value: val,
                    });
                }
            }
            commands.push(Command::AddDevice {
                track,
                position,
                kind: module_kind,
                module_version: desc.version,
                enabled: true,
                params: Default::default(),
            });
        } else {
            return Applied::failed(&format_args!("unknown factory device {device_kind}"));
        }

        for (key_str, raw_val) in params {
            let key = match ParamKey::new(key_str.as_str()) {
                Ok(key) => key,
                Err(_) => return Applied::failed(&LibraryError::InvalidParameterKey(key_str)),
            };
            let normalized = if raw_val == 0.0 { 0.0 } else { raw_val };
            commands.push(Command::SetDeviceParam {
                id: predicted_dev,
                key,
                value: f64::from(normalized),
            });
        }

        let applied = if commands.len() == 1 {
            self.commit(commands.remove(0))
        } else {
            self.commit(Command::Batch(commands))
        };
        if applied.changed {
            self.active_device_presets
                .insert(predicted_dev, preset_name);
        }
        applied
    }

    pub fn insert_catalog_entry(
        &mut self,
        id: &CatalogEntryId,
        track: TrackId,
        start: Tick,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(owner) = self.project.track(track) else {
            return Applied::failed(&purloom_core::Error::MissingTrack(track));
        };
        let dev_count = owner.devices.len();
        match id {
            CatalogEntryId::FactoryDevice { kind, .. } => {
                self.insert_factory_device(kind, track, Some(dev_count))
            }
            CatalogEntryId::FactoryPreset {
                device_kind,
                preset_name,
            } => {
                let values = resolve_preset_params(device_kind, preset_name).or_else(|| {
                    let def = purloom_engine::factory_def(device_kind, 1)?.ok()?;
                    let found = def
                        .suite
                        .0
                        .presets
                        .iter()
                        .find(|p| p.name == *preset_name)?;
                    Some(
                        found
                            .values
                            .iter()
                            .map(|(k, &v)| (k.as_str().to_owned(), v as f32))
                            .collect(),
                    )
                });
                let Some(params) = values else {
                    return Applied::failed(&format_args!(
                        "factory preset '{}' not found for '{}'",
                        preset_name, device_kind
                    ));
                };
                self.insert_device_with_preset_params(
                    track,
                    dev_count,
                    device_kind,
                    preset_name.clone(),
                    params,
                )
            }
            CatalogEntryId::UserPreset { path, device_kind } => {
                let preset = match read_and_validate_preset_file(path) {
                    Ok(preset) => preset,
                    Err(err) => return Applied::failed(&err),
                };
                if !device_kind.trim().is_empty() && preset.device_kind != *device_kind {
                    return Applied::failed(&LibraryError::DeviceKindMismatch {
                        expected: device_kind.clone(),
                        actual: preset.device_kind,
                    });
                }
                self.insert_device_with_preset_params(
                    track,
                    dev_count,
                    &preset.device_kind.clone(),
                    preset.name,
                    preset.params,
                )
            }
            CatalogEntryId::ProjectAsset(asset_id) => {
                let Some(asset) = self.project.assets().get(asset_id) else {
                    return Applied::failed(&purloom_core::Error::MissingAsset(*asset_id));
                };
                self.commit(Command::AddClip {
                    track,
                    asset: *asset_id,
                    start,
                    source_offset: 0,
                    source_frames: asset.frames,
                })
            }
            CatalogEntryId::SampleFile(path) => self.feed(Input::ImportTo {
                destination: ImportDestination::Arrangement,
                files: vec![path.clone()],
            }),
            CatalogEntryId::ProjectFile(_) => {
                Applied::failed(&"opening project files from catalog is not supported on a track")
            }
            CatalogEntryId::MidiFile(path) => match import_project_smf(path, &Default::default()) {
                Ok((imported, _)) => {
                    let notes: Vec<NewNote> = imported
                        .note_clips()
                        .values()
                        .flat_map(|nc| {
                            nc.notes().iter().map(|n| NewNote {
                                start: Tick(
                                    n.start.0.saturating_add(nc.start.0).clamp(0, MAX_TIME),
                                ),
                                length: n.length,
                                key: n.key,
                                velocity: n.velocity,
                            })
                        })
                        .collect();
                    let length = notes
                        .iter()
                        .map(|n| n.start.0.saturating_add(n.length.0))
                        .max()
                        .unwrap_or(3_840)
                        .clamp(1, MAX_TIME);
                    let clip_id = purloom_core::ClipId(self.project.next_id());
                    let mut cmds = vec![Command::AddNoteClip {
                        track,
                        start,
                        length: Tick(length),
                    }];
                    if !notes.is_empty() {
                        cmds.push(Command::AddNotes {
                            clip: clip_id,
                            notes,
                        });
                    }
                    self.commit(Command::Batch(cmds))
                }
                Err(err) => Applied::failed(&err),
            },
        }
    }
}
