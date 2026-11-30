use std::sync::OnceLock;

use purloom_core::{
    AssetId, AssetStatus, Command, DeviceId, ModuleKind, PortDir, PortDomain, SuiteDef, Tick,
    TrackId, SUITE_KIND,
};
use purloom_devices::ModuleDescription;
use purloom_engine::factory_definitions;

use super::{refused, Studio};
use crate::editor::Applied;
use crate::workbench::{asset_name, display_text};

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
}
