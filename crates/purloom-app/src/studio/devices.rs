use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use purloom_core::{
    Addr, Command, Device, DeviceId, End, Error, ParamKey, PortDir, PortDomain, Project, Suite,
    TrackId, WireId,
};
use purloom_devices::{
    factory_device_meta, factory_presets, resolve_preset_params, Curve, FactoryCategory,
    ParameterDefinition,
};

use super::library::{
    DevicePreset, LibraryCategory, LibraryError, LibrarySource, PRESET_EXTENSION,
};
use super::{refused, Studio};
use crate::device_params;
use crate::editor::Applied;
use crate::legacy_domain::display_text;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DeviceCategory {
    Instrument,
    Effect,
    Modulator,
    Utility,
}

impl From<FactoryCategory> for DeviceCategory {
    fn from(value: FactoryCategory) -> Self {
        match value {
            FactoryCategory::Instrument => Self::Instrument,
            FactoryCategory::Effect => Self::Effect,
            FactoryCategory::Modulator => Self::Modulator,
            FactoryCategory::Utility => Self::Utility,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RichParamSpec {
    pub(crate) definition: &'static ParameterDefinition,
    pub(crate) target_kind: &'static str,
    pub(crate) target_version: u32,
    pub key: String,
    pub name: String,
    pub target_device: DeviceId,
    pub target_key: String,
    pub value: f32,
    pub default_value: f32,
    pub formatted: String,
    pub unit_symbol: &'static str,
    pub min: f32,
    pub max: f32,
    pub modulatable: bool,
    pub mod_range: f32,
    pub panel_name: Option<String>,
    pub stepped_levels: Option<u16>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParamPageSpec {
    pub name: String,
    pub param_keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ModRouteSummary {
    pub wire_id: WireId,
    pub source_device: DeviceId,
    pub source_key: String,
    pub source_name: String,
    pub target_device: DeviceId,
    pub target_key: String,
    pub amount: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetSource {
    Factory,
    User(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevicePresetRef {
    pub name: String,
    pub device_kind: String,
    pub source: PresetSource,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceRichSpec {
    pub id: DeviceId,
    pub track: TrackId,
    pub kind: String,
    pub module_version: u32,
    pub name: String,
    pub short_tag: String,
    pub subtitle: String,
    pub category: DeviceCategory,
    pub enabled: bool,
    pub is_suite: bool,
    pub active_preset: Option<String>,
    pub params: Vec<RichParamSpec>,
    pub pages: Vec<ParamPageSpec>,
    pub mod_routes: Vec<ModRouteSummary>,
}

type RegisteredParam = (&'static str, &'static ParameterDefinition);

fn find_param_def(device: &Device, key: &str) -> Option<RegisteredParam> {
    let registry = device_params::registry();
    let (kind, version) = (device.kind.as_str(), device.module_version);
    if let Some(module) = registry.module(kind, version) {
        if let Some(def) = module.description.params.get(key) {
            return Some((module.description.kind, def));
        }
    }
    let entry = registry.get(kind, version)?;
    Some((entry.kind, entry.parameters.get(key)?))
}

fn param_defs_for_leaf(device: &Device) -> impl Iterator<Item = RegisteredParam> {
    let registry = device_params::registry();
    let (kind, version) = (device.kind.as_str(), device.module_version);
    let (name, params) = if let Some(module) = registry.module(kind, version) {
        (
            module.description.kind,
            module.description.params.definitions(),
        )
    } else if let Some(entry) = registry.get(kind, version) {
        (entry.kind, entry.parameters.definitions())
    } else {
        ("", &[][..])
    };
    params.iter().map(move |definition| (name, definition))
}

fn infer_category(device: &Device, effective_kind: &str) -> DeviceCategory {
    if let Some(meta) = factory_device_meta(effective_kind) {
        return meta.category.into();
    }
    if let Some(suite) = device.inner.as_deref() {
        let has_event_in = suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Event);
        let has_audio_in = suite
            .ports
            .iter()
            .any(|p| p.dir == PortDir::In && p.domain == PortDomain::Audio);
        if has_event_in && !has_audio_in {
            return DeviceCategory::Instrument;
        }
        return DeviceCategory::Effect;
    }
    let reg = device_params::registry();
    if let Some(module) = reg.module(device.kind.as_str(), device.module_version) {
        let has_event_in = module.description.ports.iter().any(|p| {
            p.dir == purloom_devices::Dir::In && p.domain == purloom_devices::Domain::Event
        });
        let has_audio_in = module.description.ports.iter().any(|p| {
            p.dir == purloom_devices::Dir::In && p.domain == purloom_devices::Domain::Audio
        });
        let has_control_out = module.description.ports.iter().any(|p| {
            p.dir == purloom_devices::Dir::Out && p.domain == purloom_devices::Domain::Control
        });
        if has_control_out && !has_audio_in {
            return DeviceCategory::Modulator;
        }
        if has_event_in && !has_audio_in {
            return DeviceCategory::Instrument;
        }
    }
    DeviceCategory::Effect
}

fn effective_kind_for_device(device: &Device) -> String {
    device
        .inner
        .as_deref()
        .and_then(|s| s.origin.as_ref())
        .map(|o| o.kind.as_str().to_owned())
        .unwrap_or_else(|| device.kind.as_str().to_owned())
}

fn is_audio_output_port(node: Option<&Device>, key: &str) -> bool {
    let Some(dev) = node else {
        return matches!(key, "audio_in" | "audio_out");
    };
    let reg = device_params::registry();
    if let Some(module) = reg.module(dev.kind.as_str(), dev.module_version) {
        if let Some(port) = module
            .description
            .ports
            .iter()
            .find(|p| p.id.as_str() == key)
        {
            return port.domain == purloom_devices::Domain::Audio;
        }
    }
    matches!(
        key,
        "in" | "out" | "in_l" | "in_r" | "out_l" | "out_r" | "audio_in" | "audio_out"
    )
}

fn collect_mod_routes(suite: &Suite) -> Vec<ModRouteSummary> {
    let nodes_by_id: BTreeMap<DeviceId, &Device> =
        suite.nodes.iter().map(|node| (node.id, node)).collect();
    let mut routes = Vec::new();
    for wire in &suite.wires {
        let (Some(src_id), Some(dst_id)) = (wire.from.node, wire.to.node) else {
            continue;
        };
        if src_id == dst_id {
            continue;
        }
        let src_node = nodes_by_id.get(&src_id).copied();
        let dst_node = nodes_by_id.get(&dst_id).copied();
        if is_audio_output_port(src_node, wire.from.key.as_str()) {
            continue;
        }
        // Check if destination is a parameter or a control port
        let dst_is_param_or_ctrl = dst_node.is_some_and(|dst| {
            find_param_def(dst, wire.to.key.as_str()).is_some()
                || !is_audio_output_port(Some(dst), wire.to.key.as_str())
        });
        if !dst_is_param_or_ctrl {
            continue;
        }
        let source_name = src_node
            .and_then(|n| factory_device_meta(n.kind.as_str()).map(|m| m.name.to_owned()))
            .unwrap_or_else(|| {
                src_node
                    .map(|n| display_text(n.kind.as_str()))
                    .unwrap_or_else(|| format!("Node {}", src_id.0))
            });
        routes.push(ModRouteSummary {
            wire_id: wire.id,
            source_device: src_id,
            source_key: wire.from.key.as_str().to_owned(),
            source_name,
            target_device: dst_id,
            target_key: wire.to.key.as_str().to_owned(),
            amount: wire.amount,
        });
    }
    routes
}

fn build_rich_param(
    key: String,
    name: String,
    target: (&Device, &'static str, String),
    value: f32,
    def: &'static ParameterDefinition,
    mod_range: f32,
    panel_name: Option<String>,
) -> RichParamSpec {
    let (leaf, target_kind, target_key) = target;
    let spec = def.spec();
    let default_value = spec.default_normalized().value();
    let stepped_levels = match spec.curve() {
        Curve::Stepped { levels } => Some(levels),
        _ => None,
    };
    RichParamSpec {
        definition: def,
        key,
        name: display_text(&name),
        target_device: leaf.id,
        target_kind,
        target_version: leaf.module_version,
        target_key,
        value,
        default_value,
        formatted: def.format_normalized(value),
        unit_symbol: def.display_unit_symbol(),
        min: spec.min(),
        max: spec.max(),
        modulatable: spec.is_modulatable(),
        mod_range,
        panel_name,
        stepped_levels,
    }
}

fn build_device_rich_spec(
    project: &Project,
    track: TrackId,
    device: &Device,
    active_preset: Option<String>,
) -> DeviceRichSpec {
    let effective_kind = effective_kind_for_device(device);
    let meta = factory_device_meta(&effective_kind);
    let category = infer_category(device, &effective_kind);

    let name = device
        .inner
        .as_deref()
        .map(|s| display_text(&s.name))
        .filter(|s| !s.is_empty())
        .or_else(|| meta.map(|m| m.name.to_owned()))
        .unwrap_or_else(|| display_text(&effective_kind));
    let short_tag = meta
        .map(|m| m.short_tag.to_owned())
        .unwrap_or_else(|| name.chars().take(4).collect::<String>().to_uppercase());
    let subtitle = meta
        .map(|m| m.subtitle.to_owned())
        .unwrap_or_else(|| effective_kind.clone());

    let mut params = Vec::new();
    let mut pages = Vec::new();
    let mut mod_routes = Vec::new();

    if let Some(suite) = device.inner.as_deref() {
        mod_routes = collect_mod_routes(suite);
        let mut mod_sums: BTreeMap<(DeviceId, String), f32> = BTreeMap::new();
        for route in &mod_routes {
            *mod_sums
                .entry((route.target_device, route.target_key.clone()))
                .or_insert(0.0) += route.amount.abs() as f32;
        }

        let mut key_to_panel: BTreeMap<String, String> = BTreeMap::new();
        for panel in &suite.panels {
            let mut pkeys = Vec::new();
            for binding in &panel.bindings {
                let k = binding.exposed.as_str().to_owned();
                key_to_panel
                    .entry(k.clone())
                    .or_insert_with(|| panel.name.clone());
                pkeys.push(k);
            }
            if !pkeys.is_empty() {
                pages.push(ParamPageSpec {
                    name: display_text(&panel.name),
                    param_keys: pkeys,
                });
            }
        }

        let mut covered_leaf_keys: BTreeSet<(DeviceId, String)> = BTreeSet::new();
        let mut unpanelled_keys = Vec::new();

        for exposed in &suite.exposed {
            let addr = Addr {
                device: device.id,
                key: exposed.key.clone(),
            };
            let Some(leaf) = project.resolve(&addr) else {
                continue;
            };
            let Some(leaf_dev) = project.device(leaf.device) else {
                continue;
            };
            let Some((kind, def)) = find_param_def(leaf_dev, leaf.key.as_str()) else {
                continue;
            };
            let val = device_params::resolve(project, &addr)
                .map(|(_, v)| v as f32)
                .unwrap_or_else(|| def.spec().default_normalized().value());
            let mod_range = mod_sums
                .get(&(leaf.device, leaf.key.as_str().to_owned()))
                .copied()
                .unwrap_or(0.0);
            let panel_name = key_to_panel.get(exposed.key.as_str()).cloned();
            if panel_name.is_none() {
                unpanelled_keys.push(exposed.key.as_str().to_owned());
            }
            covered_leaf_keys.insert((leaf.device, leaf.key.as_str().to_owned()));
            params.push(build_rich_param(
                exposed.key.as_str().to_owned(),
                exposed.name.clone(),
                (leaf_dev, kind, leaf.key.as_str().to_owned()),
                val,
                def,
                mod_range,
                panel_name,
            ));
        }

        // Also include ALL non-exposed leaf node parameters so no parameter is ever hidden
        for node in &suite.nodes {
            if node.inner.is_some() {
                continue;
            }
            let node_label = factory_device_meta(node.kind.as_str())
                .map(|m| m.name.to_owned())
                .unwrap_or_else(|| display_text(node.kind.as_str()));
            for (kind, def) in param_defs_for_leaf(node) {
                let pkey_str = def.id().as_str();
                if covered_leaf_keys.contains(&(node.id, pkey_str.to_owned())) {
                    continue;
                }
                let val = ParamKey::new(pkey_str)
                    .ok()
                    .and_then(|pk| node.params.get(&pk).copied())
                    .map(|v| v as f32)
                    .unwrap_or_else(|| def.spec().default_normalized().value());
                let mod_range = mod_sums
                    .get(&(node.id, pkey_str.to_owned()))
                    .copied()
                    .unwrap_or(0.0);
                let qualified_key = format!("{}.{}", node.id.0, pkey_str);
                unpanelled_keys.push(qualified_key.clone());
                params.push(build_rich_param(
                    qualified_key,
                    format!("{} {}", node_label, def.name()),
                    (node, kind, pkey_str.to_owned()),
                    val,
                    def,
                    mod_range,
                    None,
                ));
            }
        }

        if !unpanelled_keys.is_empty() {
            let page_name = if pages.is_empty() { "Main" } else { "All" };
            pages.push(ParamPageSpec {
                name: page_name.to_owned(),
                param_keys: unpanelled_keys,
            });
        }
    } else {
        let mut pkeys = Vec::new();
        for (kind, def) in param_defs_for_leaf(device) {
            let pkey_str = def.id().as_str().to_owned();
            let val = ParamKey::new(&pkey_str)
                .ok()
                .and_then(|pk| device.params.get(&pk).copied())
                .map(|v| v as f32)
                .unwrap_or_else(|| def.spec().default_normalized().value());
            pkeys.push(pkey_str.clone());
            params.push(build_rich_param(
                pkey_str.clone(),
                def.name().to_owned(),
                (device, kind, pkey_str),
                val,
                def,
                0.0,
                Some("Main".to_owned()),
            ));
        }
        if !pkeys.is_empty() {
            pages.push(ParamPageSpec {
                name: "Main".to_owned(),
                param_keys: pkeys,
            });
        }
    }

    DeviceRichSpec {
        id: device.id,
        track,
        kind: effective_kind,
        module_version: device.module_version,
        name,
        short_tag,
        subtitle,
        category,
        enabled: device.enabled,
        is_suite: device.inner.is_some(),
        active_preset,
        params,
        pages,
        mod_routes,
    }
}

fn find_device_with_track(project: &Project, id: DeviceId) -> Option<(TrackId, &Device)> {
    for track in project.tracks() {
        if let Some(dev) = track.devices.iter().find(|d| d.id == id) {
            return Some((track.id, dev));
        }
    }
    None
}

pub(super) fn suite_contains_node(suite: &Suite, target: DeviceId) -> bool {
    suite.nodes.iter().any(|node| {
        node.id == target
            || node
                .inner
                .as_deref()
                .is_some_and(|sub| suite_contains_node(sub, target))
    })
}

pub(super) fn top_level_device_for(project: &Project, id: DeviceId) -> Option<DeviceId> {
    for track in project.tracks() {
        for dev in &track.devices {
            if dev.id == id
                || dev
                    .inner
                    .as_deref()
                    .is_some_and(|suite| suite_contains_node(suite, id))
            {
                return Some(dev.id);
            }
        }
    }
    None
}

fn sanitize_preset_filename(kind: &str, name: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    format!("{}_{}.{}", clean(kind), clean(name), PRESET_EXTENSION)
}

impl Studio {
    pub fn device_rich_spec(&self, device: DeviceId) -> Option<DeviceRichSpec> {
        if !self.is_open() {
            return None;
        }
        let (track_id, dev) = find_device_with_track(&self.project, device)?;
        let active = self.active_device_presets.get(&device).cloned();
        Some(build_device_rich_spec(&self.project, track_id, dev, active))
    }

    pub fn track_devices_rich(&self, track: TrackId) -> Vec<DeviceRichSpec> {
        if !self.is_open() {
            return Vec::new();
        }
        let Some(track_data) = self.project.track(track) else {
            return Vec::new();
        };
        track_data
            .devices
            .iter()
            .map(|dev| {
                let active = self.active_device_presets.get(&dev.id).cloned();
                build_device_rich_spec(&self.project, track, dev, active)
            })
            .collect()
    }

    pub fn set_device_param_by_key(
        &mut self,
        device_id: DeviceId,
        key: &str,
        normalized_value: f32,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Some(device) = self.project.device(device_id) else {
            return Applied::failed(&Error::MissingDevice(device_id));
        };
        let clamped = if normalized_value.is_finite() {
            f64::from(normalized_value.clamp(0.0, 1.0))
        } else {
            return Applied::failed(&"parameter value must be finite");
        };

        let (target_device, target_key) = if let Some(suite) = device.inner.as_deref() {
            if let Ok(pkey) = ParamKey::new(key) {
                let addr = Addr {
                    device: device_id,
                    key: pkey,
                };
                if let Some(leaf) = self.project.resolve(&addr) {
                    (leaf.device, leaf.key)
                } else if let Some((nid_str, raw_key)) = key.split_once('.') {
                    let Ok(nid) = nid_str.parse::<u64>() else {
                        return Applied::failed(&format_args!("unknown parameter key '{key}'"));
                    };
                    let target_id = DeviceId(nid);
                    if !suite_contains_node(suite, target_id)
                        || self
                            .project
                            .device(target_id)
                            .is_none_or(|d| d.inner.is_some())
                    {
                        return Applied::failed(&format_args!(
                            "parameter node '{nid}' does not belong to device {}",
                            device_id.0
                        ));
                    }
                    let Ok(pk) = ParamKey::new(raw_key) else {
                        return Applied::failed(&format_args!("invalid parameter key '{key}'"));
                    };
                    (target_id, pk)
                } else {
                    return Applied::failed(&format_args!("unknown suite parameter '{key}'"));
                }
            } else {
                return Applied::failed(&format_args!("invalid parameter key '{key}'"));
            }
        } else {
            let Ok(pk) = ParamKey::new(key) else {
                return Applied::failed(&format_args!("invalid parameter key '{key}'"));
            };
            (device_id, pk)
        };

        let applied = self.commit(Command::SetDeviceParam {
            id: target_device,
            key: target_key,
            value: clamped,
        });
        if applied.changed {
            self.active_device_presets.remove(&device_id);
        }
        applied
    }

    pub fn device_mod_routes(&self, device_id: DeviceId) -> Vec<ModRouteSummary> {
        if !self.is_open() {
            return Vec::new();
        }
        let Some(device) = self.project.device(device_id) else {
            return Vec::new();
        };
        let Some(suite) = device.inner.as_deref() else {
            return Vec::new();
        };
        collect_mod_routes(suite)
    }

    pub fn add_mod_route(
        &mut self,
        suite_device: DeviceId,
        source_node: DeviceId,
        source_key: &str,
        target_node: DeviceId,
        target_key: &str,
        amount: f64,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        let Ok(from_key) = ParamKey::new(source_key) else {
            return Applied::failed(&format_args!("invalid source key '{source_key}'"));
        };
        let Ok(to_key) = ParamKey::new(target_key) else {
            return Applied::failed(&format_args!("invalid target key '{target_key}'"));
        };
        if !amount.is_finite() {
            return Applied::failed(&"modulation amount must be finite");
        }
        self.commit(Command::Connect {
            owner: suite_device,
            from: End {
                node: Some(source_node),
                key: from_key,
            },
            to: End {
                node: Some(target_node),
                key: to_key,
            },
            amount,
        })
    }

    pub fn set_mod_route_amount(&mut self, wire_id: WireId, amount: f64) -> Applied {
        if !self.is_open() {
            return refused();
        }
        if !amount.is_finite() {
            return Applied::failed(&"modulation amount must be finite");
        }
        self.commit(Command::SetWireAmount {
            id: wire_id,
            amount,
        })
    }

    pub fn remove_mod_route(&mut self, wire_id: WireId) -> Applied {
        if !self.is_open() {
            return refused();
        }
        self.commit(Command::Disconnect { id: wire_id })
    }

    pub fn list_device_presets(&self, device_id: DeviceId) -> Vec<DevicePresetRef> {
        if !self.is_open() {
            return Vec::new();
        }
        let Some(device) = self.project.device(device_id) else {
            return Vec::new();
        };
        let kind = effective_kind_for_device(device);
        let mut refs = Vec::new();
        let mut seen_factory = BTreeSet::new();

        for preset in factory_presets(&kind) {
            if seen_factory.insert(preset.name.clone()) {
                refs.push(DevicePresetRef {
                    name: preset.name,
                    device_kind: kind.clone(),
                    source: PresetSource::Factory,
                });
            }
        }
        if let Some(suite) = device.inner.as_deref() {
            for preset in &suite.presets {
                if seen_factory.insert(preset.name.clone()) {
                    refs.push(DevicePresetRef {
                        name: preset.name.clone(),
                        device_kind: kind.clone(),
                        source: PresetSource::Factory,
                    });
                }
            }
        }

        for entry in self.library.search("", LibraryCategory::Presets) {
            if let LibrarySource::UserPreset(path) = entry.source {
                if let Ok(raw) = fs::read(&path) {
                    if let Ok(preset) = serde_json::from_slice::<DevicePreset>(&raw) {
                        if preset.device_kind == kind {
                            refs.push(DevicePresetRef {
                                name: preset.name,
                                device_kind: kind.clone(),
                                source: PresetSource::User(path),
                            });
                        }
                    }
                }
            }
        }
        refs
    }

    pub fn load_device_preset_ref(
        &mut self,
        track_id: TrackId,
        device_id: DeviceId,
        preset_ref: &DevicePresetRef,
    ) -> Applied {
        if !self.is_open() {
            return refused();
        }
        match &preset_ref.source {
            PresetSource::Factory => {
                let values = resolve_preset_params(&preset_ref.device_kind, &preset_ref.name)
                    .or_else(|| {
                        let dev = self.project.device(device_id)?;
                        let suite = dev.inner.as_deref()?;
                        let found = suite.presets.iter().find(|p| p.name == preset_ref.name)?;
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
                        preset_ref.name, preset_ref.device_kind
                    ));
                };
                let preset = DevicePreset::new(
                    preset_ref.name.clone(),
                    preset_ref.device_kind.clone(),
                    Vec::new(),
                    params,
                );
                let before_rev = self.revision;
                if let Err(err) = self.apply_device_preset(track_id, device_id, &preset) {
                    return Applied::failed(&err);
                }
                self.active_device_presets
                    .insert(device_id, preset_ref.name.clone());
                Applied {
                    changed: self.revision != before_rev,
                    ..Applied::default()
                }
            }
            PresetSource::User(path) => {
                let before_rev = self.revision;
                match self.load_device_preset(track_id, device_id, path) {
                    Ok(preset) => {
                        self.active_device_presets.insert(device_id, preset.name);
                        Applied {
                            changed: self.revision != before_rev,
                            ..Applied::default()
                        }
                    }
                    Err(err) => Applied::failed(&err),
                }
            }
        }
    }

    pub fn save_user_device_preset(
        &mut self,
        track_id: TrackId,
        device_id: DeviceId,
        name: impl Into<String>,
        tags: Vec<String>,
    ) -> Result<DevicePresetRef, LibraryError> {
        let name = name.into();
        let folder = self.folder.as_deref().ok_or(LibraryError::NoProject)?;
        let presets_dir = folder.join("Presets");
        let dev = self
            .project
            .track(track_id)
            .ok_or(LibraryError::MissingTrack(track_id))?
            .devices
            .iter()
            .find(|d| d.id == device_id)
            .ok_or(LibraryError::MissingDevice {
                track_id,
                device_id,
            })?;
        let kind = effective_kind_for_device(dev);
        let filename = sanitize_preset_filename(&kind, &name);
        let path = presets_dir.join(filename);
        let preset = self.save_device_preset(track_id, device_id, &path, name, tags)?;
        self.library.add_root(presets_dir);
        self.library.refresh();
        self.active_device_presets
            .insert(device_id, preset.name.clone());
        Ok(DevicePresetRef {
            name: preset.name,
            device_kind: preset.device_kind,
            source: PresetSource::User(path),
        })
    }
}
