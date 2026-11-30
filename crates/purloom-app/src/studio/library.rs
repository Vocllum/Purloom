use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use purloom_audio_io::atomic_write_bytes;
use purloom_core::{
    load_suite_from_str, Addr, Command, Device, DeviceId, ParamKey, PortDir, PortDomain, TrackId,
};
use purloom_devices::factory::TEMPLATES;
use serde::{Deserialize, Serialize};

use super::{Studio, NO_PROJECT};
use crate::device_params;

pub const PRESET_SCHEMA_VERSION: u32 = 1;
pub const PRESET_EXTENSION: &str = "purloom-preset";

const MAX_PRESET_FILE_BYTES: u64 = 1024 * 1024;
const MAX_SCAN_DEPTH: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum LibraryCategory {
    All,
    Instruments,
    Effects,
    Plugins,
    Samples,
    Midi,
    Projects,
    Presets,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibrarySource {
    FactoryTemplate { kind: String, version: u32 },
    LocalFile(PathBuf),
    UserPreset(PathBuf),
    ExternalPlugin { uid: String, path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub id: String,
    pub display_name: String,
    pub category: LibraryCategory,
    pub source: LibrarySource,
    pub tags: Vec<String>,
    pub file_size: u64,
    pub modified_unix_s: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalPluginRef {
    pub uid: String,
    pub display_name: String,
    pub path: PathBuf,
    pub tags: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshStats {
    pub scanned_files: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged_skipped: usize,
    pub removed: usize,
    pub cycles_skipped: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DevicePreset {
    pub schema_version: u32,
    pub name: String,
    pub device_kind: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub params: BTreeMap<String, f32>,
}

impl DevicePreset {
    pub fn new(
        name: impl Into<String>,
        device_kind: impl Into<String>,
        tags: Vec<String>,
        params: BTreeMap<String, f32>,
    ) -> Self {
        Self {
            schema_version: PRESET_SCHEMA_VERSION,
            name: name.into(),
            device_kind: device_kind.into(),
            tags,
            params,
        }
    }

    pub fn validate(&self) -> Result<(), LibraryError> {
        if self.schema_version != PRESET_SCHEMA_VERSION {
            return Err(LibraryError::UnsupportedSchemaVersion {
                expected: PRESET_SCHEMA_VERSION,
                actual: self.schema_version,
            });
        }
        if self.name.trim().is_empty() {
            return Err(LibraryError::InvalidPreset(
                "preset name must not be empty".to_owned(),
            ));
        }
        if self.device_kind.trim().is_empty() {
            return Err(LibraryError::InvalidPreset(
                "preset device_kind must not be empty".to_owned(),
            ));
        }
        for (key, &value) in &self.params {
            ParamKey::new(key).map_err(|_| LibraryError::InvalidParameterKey(key.clone()))?;
            if !value.is_finite() || !(0.0..=1.0).contains(&value) {
                return Err(LibraryError::InvalidParameterValue {
                    key: key.clone(),
                    value,
                });
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum LibraryError {
    NoProject,
    MissingTrack(TrackId),
    MissingDevice {
        track_id: TrackId,
        device_id: DeviceId,
    },
    UnsupportedSchemaVersion {
        expected: u32,
        actual: u32,
    },
    DeviceKindMismatch {
        expected: String,
        actual: String,
    },
    InvalidParameterKey(String),
    InvalidParameterValue {
        key: String,
        value: f32,
    },
    UnknownParameter {
        device_kind: String,
        key: String,
    },
    InvalidPreset(String),
    CommitFailed(String),
    Io {
        path: PathBuf,
        source: io::Error,
    },
}

impl fmt::Display for LibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoProject => f.write_str(NO_PROJECT),
            Self::MissingTrack(id) => write!(f, "track {} does not exist", id.0),
            Self::MissingDevice {
                track_id,
                device_id,
            } => write!(
                f,
                "device {} does not exist on track {}",
                device_id.0, track_id.0
            ),
            Self::UnsupportedSchemaVersion { expected, actual } => write!(
                f,
                "unsupported preset schema version {actual} (expected {expected})"
            ),
            Self::DeviceKindMismatch { expected, actual } => write!(
                f,
                "preset device kind '{actual}' does not match target device '{expected}'"
            ),
            Self::InvalidParameterKey(key) => write!(f, "invalid preset parameter key '{key}'"),
            Self::InvalidParameterValue { key, value } => write!(
                f,
                "invalid normalized value {value} for preset parameter '{key}'"
            ),
            Self::UnknownParameter { device_kind, key } => {
                write!(f, "parameter '{key}' does not exist on '{device_kind}'")
            }
            Self::InvalidPreset(reason) => write!(f, "invalid preset file: {reason}"),
            Self::CommitFailed(reason) => write!(f, "failed to apply preset: {reason}"),
            Self::Io { path, source } => {
                write!(f, "library I/O error at {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for LibraryError {}

#[derive(Clone, Debug)]
pub struct MediaLibraryIndex {
    roots: Vec<PathBuf>,
    factory_entries: Vec<LibraryEntry>,
    local_files: BTreeMap<PathBuf, LibraryEntry>,
    external_plugins: BTreeMap<String, LibraryEntry>,
}

impl Default for MediaLibraryIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaLibraryIndex {
    pub fn new() -> Self {
        Self {
            roots: Vec::new(),
            factory_entries: build_factory_entries(),
            local_files: BTreeMap::new(),
            external_plugins: BTreeMap::new(),
        }
    }

    pub fn with_roots(roots: Vec<PathBuf>) -> Self {
        let mut index = Self::new();
        for root in roots {
            index.add_root(root);
        }
        index
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn add_root(&mut self, root: impl Into<PathBuf>) {
        let root = root.into();
        if !self.roots.contains(&root) {
            self.roots.push(root);
        }
    }

    pub fn remove_root(&mut self, root: &Path) -> bool {
        let before = self.roots.len();
        self.roots.retain(|candidate| candidate != root);
        self.roots.len() != before
    }

    pub fn set_external_plugins(&mut self, plugins: Vec<ExternalPluginRef>) {
        self.external_plugins.clear();
        for plugin in plugins {
            self.add_external_plugin(plugin);
        }
    }

    pub fn add_external_plugin(&mut self, plugin: ExternalPluginRef) {
        let entry = LibraryEntry {
            id: format!("plugin:{}", plugin.uid),
            display_name: plugin.display_name,
            category: LibraryCategory::Plugins,
            source: LibrarySource::ExternalPlugin {
                uid: plugin.uid.clone(),
                path: plugin.path,
            },
            tags: normalize_tags(plugin.tags),
            file_size: 0,
            modified_unix_s: 0,
        };
        self.external_plugins.insert(plugin.uid, entry);
    }

    pub fn remove_external_plugin(&mut self, uid: &str) -> bool {
        self.external_plugins.remove(uid).is_some()
    }

    /// Recursively scans configured root directories with canonicalized cycle protection.
    /// Files with unchanged `(size, modified_unix_s)` are skipped; deleted files are removed.
    pub fn refresh(&mut self) -> RefreshStats {
        let mut stats = RefreshStats::default();
        let mut visited_dirs = HashSet::new();
        let mut seen_files = BTreeSet::new();
        let roots = self.roots.clone();

        for root in roots {
            let Ok(canonical_root) = fs::canonicalize(&root) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&canonical_root) else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            if !visited_dirs.insert(canonical_root.clone()) {
                stats.cycles_skipped += 1;
                continue;
            }
            self.scan_dir(
                &canonical_root,
                0,
                &mut visited_dirs,
                &mut seen_files,
                &mut stats,
            );
        }

        let stale_keys: Vec<PathBuf> = self
            .local_files
            .keys()
            .filter(|path| !seen_files.contains(*path))
            .cloned()
            .collect();
        for key in stale_keys {
            if self.local_files.remove(&key).is_some() {
                stats.removed += 1;
            }
        }

        stats
    }

    fn scan_dir(
        &mut self,
        dir: &Path,
        depth: usize,
        visited_dirs: &mut HashSet<PathBuf>,
        seen_files: &mut BTreeSet<PathBuf>,
        stats: &mut RefreshStats,
    ) {
        if depth >= MAX_SCAN_DEPTH {
            return;
        }
        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = read_dir
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .collect();
        paths.sort();

        for path in paths {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                let Ok(canonical_dir) = fs::canonicalize(&path) else {
                    continue;
                };
                if visited_dirs.insert(canonical_dir.clone()) {
                    self.scan_dir(&canonical_dir, depth + 1, visited_dirs, seen_files, stats);
                } else {
                    stats.cycles_skipped += 1;
                }
            } else if meta.is_file() {
                let Some(category) = category_for_path(&path) else {
                    continue;
                };
                stats.scanned_files += 1;
                let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                let file_size = meta.len();
                let modified_unix_s = modified_unix_seconds(&meta);
                seen_files.insert(key.clone());

                if let Some(existing) = self.local_files.get(&key) {
                    if existing.file_size == file_size
                        && existing.modified_unix_s == modified_unix_s
                    {
                        stats.unchanged_skipped += 1;
                        continue;
                    }
                    let entry = build_file_entry(&key, category, file_size, modified_unix_s);
                    self.local_files.insert(key, entry);
                    stats.updated += 1;
                } else {
                    let entry = build_file_entry(&key, category, file_size, modified_unix_s);
                    self.local_files.insert(key, entry);
                    stats.added += 1;
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        self.factory_entries.len() + self.local_files.len() + self.external_plugins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn entries(&self) -> Vec<LibraryEntry> {
        self.search("", LibraryCategory::All)
    }

    /// Deterministically searches entries by category with ranking:
    /// `exact > prefix > word-boundary > subsequence`, tie-broken by display name.
    pub fn search(&self, query: &str, category: LibraryCategory) -> Vec<LibraryEntry> {
        let trimmed = query.trim();
        let all = self
            .factory_entries
            .iter()
            .chain(self.local_files.values())
            .chain(self.external_plugins.values())
            .filter(|entry| category == LibraryCategory::All || entry.category == category);

        if trimmed.is_empty() {
            let mut results: Vec<LibraryEntry> = all.cloned().collect();
            results.sort_by(|a, b| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
                    .then_with(|| a.display_name.cmp(&b.display_name))
                    .then_with(|| a.id.cmp(&b.id))
            });
            return results;
        }

        let query_chars: Vec<char> = trimmed.to_lowercase().chars().collect();
        let mut ranked: Vec<(u8, MatchTier, String, &LibraryEntry)> = all
            .filter_map(|entry| {
                let (field_priority, tier) = rank_entry(entry, &query_chars)?;
                Some((
                    field_priority,
                    tier,
                    entry.display_name.to_lowercase(),
                    entry,
                ))
            })
            .collect();

        ranked.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.display_name.cmp(&b.3.display_name))
                .then_with(|| a.3.id.cmp(&b.3.id))
        });

        ranked
            .into_iter()
            .map(|(_, _, _, entry)| entry.clone())
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MatchTier {
    Exact = 0,
    Prefix = 1,
    WordBoundary = 2,
    Subsequence = 3,
}

fn rank_entry(entry: &LibraryEntry, query_chars: &[char]) -> Option<(u8, MatchTier)> {
    if let Some(tier) = rank_text(&entry.display_name, query_chars) {
        return Some((0, tier));
    }
    let best_tag = entry
        .tags
        .iter()
        .filter_map(|tag| rank_text(tag, query_chars))
        .min()?;
    Some((1, best_tag))
}

fn rank_text(candidate: &str, query_chars: &[char]) -> Option<MatchTier> {
    if query_chars.is_empty() {
        return Some(MatchTier::Exact);
    }
    let orig_chars: Vec<char> = candidate.chars().collect();
    let lower_chars: Vec<char> = orig_chars.iter().flat_map(|ch| ch.to_lowercase()).collect();

    if lower_chars == query_chars {
        return Some(MatchTier::Exact);
    }
    if lower_chars.starts_with(query_chars) {
        return Some(MatchTier::Prefix);
    }

    let boundaries = compute_word_boundaries(&orig_chars, lower_chars.len());
    for (idx, &is_boundary) in boundaries.iter().enumerate() {
        if is_boundary && lower_chars[idx..].starts_with(query_chars) {
            return Some(MatchTier::WordBoundary);
        }
    }
    if matches_word_boundary_subsequence(&lower_chars, &boundaries, query_chars) {
        return Some(MatchTier::WordBoundary);
    }
    if is_subsequence(&lower_chars, query_chars) {
        return Some(MatchTier::Subsequence);
    }
    None
}

fn is_separator(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '.' | '/' | '\\' | ':')
}

fn compute_word_boundaries(orig_chars: &[char], lower_len: usize) -> Vec<bool> {
    let mut flags = Vec::with_capacity(lower_len);
    let mut prev: Option<char> = None;
    for &ch in orig_chars {
        let is_boundary = match prev {
            None => !is_separator(ch),
            Some(p) => {
                !is_separator(ch) && (is_separator(p) || (p.is_lowercase() && ch.is_uppercase()))
            }
        };
        let mut first = true;
        for _ in ch.to_lowercase() {
            flags.push(first && is_boundary);
            first = false;
        }
        prev = Some(ch);
    }
    flags
}

fn matches_word_boundary_subsequence(cand: &[char], boundaries: &[bool], query: &[char]) -> bool {
    let q_len = query.len();
    let c_len = cand.len();
    if q_len == 0 || q_len > c_len {
        return false;
    }

    // Track reachable next query positions:
    // - contiguous[j]: can match query[j..] continuing directly at cand[i]
    // - boundary_only[j]: can match query[j..] starting at any boundary >= i
    let mut contiguous = vec![false; q_len + 1];
    let mut boundary_only = vec![false; q_len + 1];
    boundary_only[0] = true;

    for i in 0..c_len {
        let is_b = boundaries[i];
        let ch = cand[i];
        let mut next_contiguous = vec![false; q_len + 1];
        let mut next_boundary = boundary_only.clone();

        for j in 0..q_len {
            let can_use = contiguous[j] || (is_b && boundary_only[j]);
            if can_use && ch == query[j] {
                if j + 1 == q_len {
                    return true;
                }
                next_contiguous[j + 1] = true;
                next_boundary[j + 1] = true;
            }
        }

        contiguous = next_contiguous;
        boundary_only = next_boundary;
    }

    false
}

fn is_subsequence(cand: &[char], query: &[char]) -> bool {
    let mut qi = 0;
    for &ch in cand {
        if ch == query[qi] {
            qi += 1;
            if qi == query.len() {
                return true;
            }
        }
    }
    false
}

fn build_factory_entries() -> Vec<LibraryEntry> {
    let mut entries = Vec::with_capacity(TEMPLATES.len());
    for template in TEMPLATES {
        let Ok(def) = load_suite_from_str(template.json) else {
            continue;
        };
        let is_effect = def
            .suite
            .0
            .ports
            .iter()
            .any(|port| port.dir == PortDir::In && port.domain == PortDomain::Audio);
        let category = if is_effect {
            LibraryCategory::Effects
        } else {
            LibraryCategory::Instruments
        };
        let role_tag = if is_effect { "effect" } else { "instrument" };
        let tags = normalize_tags(vec![
            "factory".to_owned(),
            role_tag.to_owned(),
            template.kind.to_owned(),
        ]);
        entries.push(LibraryEntry {
            id: format!("factory:{}@{}", template.kind, template.version),
            display_name: def.name,
            category,
            source: LibrarySource::FactoryTemplate {
                kind: template.kind.to_owned(),
                version: template.version,
            },
            tags,
            file_size: 0,
            modified_unix_s: 0,
        });
    }
    entries
}

fn category_for_path(path: &Path) -> Option<LibraryCategory> {
    let ext = path.extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("wav") {
        Some(LibraryCategory::Samples)
    } else if ext.eq_ignore_ascii_case("mid") {
        Some(LibraryCategory::Midi)
    } else if ext.eq_ignore_ascii_case("dawproject") {
        Some(LibraryCategory::Projects)
    } else if ext.eq_ignore_ascii_case(PRESET_EXTENSION) {
        Some(LibraryCategory::Presets)
    } else {
        None
    }
}

fn build_file_entry(
    path: &Path,
    category: LibraryCategory,
    file_size: u64,
    modified_unix_s: u64,
) -> LibraryEntry {
    let fallback_name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("unnamed")
        .to_owned();

    if category == LibraryCategory::Presets {
        let (display_name, tags) = read_preset_index_metadata(path, file_size)
            .unwrap_or_else(|| (fallback_name, vec!["preset".to_owned()]));
        return LibraryEntry {
            id: format!("preset:{}", path.to_string_lossy()),
            display_name,
            category,
            source: LibrarySource::UserPreset(path.to_path_buf()),
            tags,
            file_size,
            modified_unix_s,
        };
    }

    let kind_tag = match category {
        LibraryCategory::Samples => "wav",
        LibraryCategory::Midi => "midi",
        LibraryCategory::Projects => "dawproject",
        _ => "file",
    };

    LibraryEntry {
        id: format!("file:{}", path.to_string_lossy()),
        display_name: fallback_name,
        category,
        source: LibrarySource::LocalFile(path.to_path_buf()),
        tags: vec![kind_tag.to_owned()],
        file_size,
        modified_unix_s,
    }
}

fn read_preset_index_metadata(path: &Path, file_size: u64) -> Option<(String, Vec<String>)> {
    if file_size > MAX_PRESET_FILE_BYTES {
        return None;
    }
    let raw = fs::read(path).ok()?;
    let preset: DevicePreset = serde_json::from_slice(&raw).ok()?;
    preset.validate().ok()?;
    let mut tags = preset.tags;
    tags.push(preset.device_kind);
    tags.push("preset".to_owned());
    Some((preset.name, normalize_tags(tags)))
}

fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for tag in tags {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_lowercase();
        if seen.insert(lower) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

fn modified_unix_seconds(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn effective_device_kind(device: &Device) -> String {
    if let Some(suite) = device.inner.as_deref() {
        if let Some(origin) = &suite.origin {
            return origin.kind.as_str().to_owned();
        }
        if !suite.name.is_empty() {
            return format!("{}:{}", device.kind.as_str(), suite.name);
        }
    }
    device.kind.as_str().to_owned()
}

fn normalize_f32(value: f32) -> f32 {
    if value == 0.0 {
        0.0
    } else {
        value
    }
}

fn find_track_device(
    studio: &Studio,
    track_id: TrackId,
    device_id: DeviceId,
) -> Result<&Device, LibraryError> {
    if !studio.is_open() {
        return Err(LibraryError::NoProject);
    }
    if !studio.has_track(track_id) {
        return Err(LibraryError::MissingTrack(track_id));
    }
    if studio.project.owner_track(device_id) != Some(track_id) {
        return Err(LibraryError::MissingDevice {
            track_id,
            device_id,
        });
    }
    studio
        .project
        .device(device_id)
        .ok_or(LibraryError::MissingDevice {
            track_id,
            device_id,
        })
}

fn capture_device_params(
    studio: &Studio,
    device_id: DeviceId,
    device: &Device,
) -> Result<BTreeMap<String, f32>, LibraryError> {
    let mut params = BTreeMap::new();
    if let Some(suite) = device.inner.as_deref() {
        for exposed in &suite.exposed {
            let addr = Addr {
                device: device_id,
                key: exposed.key.clone(),
            };
            let resolved_value = device_params::resolve(&studio.project, &addr)
                .map(|(_, val)| val)
                .or_else(|| {
                    let leaf = studio.project.resolve(&addr)?;
                    studio
                        .project
                        .device(leaf.device)?
                        .params
                        .get(&leaf.key)
                        .copied()
                });
            if let Some(value) = resolved_value {
                let value_f32 = normalize_f32(value as f32);
                if !value_f32.is_finite() || !(0.0..=1.0).contains(&value_f32) {
                    return Err(LibraryError::InvalidParameterValue {
                        key: exposed.key.as_str().to_owned(),
                        value: value_f32,
                    });
                }
                params.insert(exposed.key.as_str().to_owned(), value_f32);
            }
        }
    } else {
        let registry = device_params::registry();
        let (kind, version) = (device.kind.as_str(), device.module_version);
        let param_set = registry
            .module(kind, version)
            .map(|module| &module.description.params)
            .or_else(|| registry.get(kind, version).map(|entry| &entry.parameters));

        if let Some(param_set) = param_set {
            for def in param_set.definitions() {
                let key_str = def.id().as_str();
                let stored = ParamKey::new(key_str)
                    .ok()
                    .and_then(|pk| device.params.get(&pk).copied());
                let raw =
                    stored.unwrap_or_else(|| f64::from(def.spec().default_normalized().value()));
                let value_f32 = normalize_f32(raw as f32);
                if !value_f32.is_finite() || !(0.0..=1.0).contains(&value_f32) {
                    return Err(LibraryError::InvalidParameterValue {
                        key: key_str.to_owned(),
                        value: value_f32,
                    });
                }
                params.insert(key_str.to_owned(), value_f32);
            }
        }

        for (key, &raw) in &device.params {
            let value_f32 = normalize_f32(raw as f32);
            if !value_f32.is_finite() || !(0.0..=1.0).contains(&value_f32) {
                return Err(LibraryError::InvalidParameterValue {
                    key: key.as_str().to_owned(),
                    value: value_f32,
                });
            }
            params.insert(key.as_str().to_owned(), value_f32);
        }
    }
    Ok(params)
}

pub(super) fn read_and_validate_preset_file(path: &Path) -> Result<DevicePreset, LibraryError> {
    let meta = fs::metadata(path).map_err(|source| LibraryError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !meta.is_file() {
        return Err(LibraryError::InvalidPreset(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_PRESET_FILE_BYTES {
        return Err(LibraryError::InvalidPreset(format!(
            "preset file exceeds {MAX_PRESET_FILE_BYTES} bytes"
        )));
    }
    let raw = fs::read(path).map_err(|source| LibraryError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let preset: DevicePreset = serde_json::from_slice(&raw)
        .map_err(|err| LibraryError::InvalidPreset(err.to_string()))?;
    preset.validate()?;
    Ok(preset)
}

impl Studio {
    /// Captures the device's normalized parameters into a `.purloom-preset` file using an atomic
    /// temp-file + sync + rename write.
    pub fn save_device_preset(
        &self,
        track_id: TrackId,
        device_id: DeviceId,
        path: &Path,
        name: impl Into<String>,
        tags: Vec<String>,
    ) -> Result<DevicePreset, LibraryError> {
        let device = find_track_device(self, track_id, device_id)?;
        let device_kind = effective_device_kind(device);
        let params = capture_device_params(self, device_id, device)?;
        let preset = DevicePreset::new(name, device_kind, normalize_tags(tags), params);
        preset.validate()?;

        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent).map_err(|source| LibraryError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        let bytes = serde_json::to_vec_pretty(&preset)
            .map_err(|err| LibraryError::InvalidPreset(err.to_string()))?;
        atomic_write_bytes(path, &bytes).map_err(|source| LibraryError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(preset)
    }

    /// Reads, validates, and applies a `.purloom-preset` file to the target device in a single
    /// undoable `Command::Batch`.
    pub fn load_device_preset(
        &mut self,
        track_id: TrackId,
        device_id: DeviceId,
        path: &Path,
    ) -> Result<DevicePreset, LibraryError> {
        let preset = read_and_validate_preset_file(path)?;
        self.apply_device_preset(track_id, device_id, &preset)?;
        Ok(preset)
    }

    /// Validates an in-memory `DevicePreset` against the target device and applies all parameters
    /// atomically in one undoable `Command::Batch`.
    pub fn apply_device_preset(
        &mut self,
        track_id: TrackId,
        device_id: DeviceId,
        preset: &DevicePreset,
    ) -> Result<(), LibraryError> {
        preset.validate()?;

        let device = find_track_device(self, track_id, device_id)?;
        let expected_kind = effective_device_kind(device);
        if preset.device_kind != expected_kind {
            return Err(LibraryError::DeviceKindMismatch {
                expected: expected_kind,
                actual: preset.device_kind.clone(),
            });
        }

        let is_suite = device.inner.is_some();
        let leaf_param_set = if is_suite {
            None
        } else {
            let registry = device_params::registry();
            let (kind, version) = (device.kind.as_str(), device.module_version);
            registry
                .module(kind, version)
                .map(|module| &module.description.params)
                .or_else(|| registry.get(kind, version).map(|entry| &entry.parameters))
        };

        let mut commands = Vec::with_capacity(preset.params.len());
        for (key_str, &raw_value) in &preset.params {
            let key = ParamKey::new(key_str)
                .map_err(|_| LibraryError::InvalidParameterKey(key_str.clone()))?;
            let value = f64::from(normalize_f32(raw_value));
            if is_suite {
                let addr = Addr {
                    device: device_id,
                    key: key.clone(),
                };
                let leaf = self
                    .project
                    .resolve(&addr)
                    .filter(|resolved| {
                        self.project
                            .device(resolved.device)
                            .is_some_and(|d| d.inner.is_none())
                    })
                    .ok_or_else(|| LibraryError::UnknownParameter {
                        device_kind: expected_kind.clone(),
                        key: key_str.clone(),
                    })?;
                commands.push(Command::SetDeviceParam {
                    id: leaf.device,
                    key: leaf.key,
                    value,
                });
            } else {
                if let Some(param_set) = leaf_param_set {
                    if param_set.get(key_str).is_none() && !device.params.contains_key(&key) {
                        return Err(LibraryError::UnknownParameter {
                            device_kind: expected_kind.clone(),
                            key: key_str.clone(),
                        });
                    }
                }
                commands.push(Command::SetDeviceParam {
                    id: device_id,
                    key,
                    value,
                });
            }
        }

        if commands.is_empty() {
            return Ok(());
        }

        let applied = self.commit(Command::Batch(commands));
        if let Some(message) = applied.message {
            return Err(LibraryError::CommitFailed(message));
        }
        if !applied.changed {
            return Err(LibraryError::CommitFailed(
                "preset batch did not produce a project change".to_owned(),
            ));
        }
        Ok(())
    }
}
