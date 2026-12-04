use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use purloom_engine::MAX_DAG_WORKERS;
use purloom_ui_core::ControlCraft;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};

const VERSION: u64 = 1;
const DEFAULT_DAG_WORKERS: usize = 1;
const LIMIT: usize = 64 * 1024;
const BACKUP_LIMIT: usize = 10;
const JSON_WHITESPACE: [char; 4] = [' ', '\t', '\r', '\n'];
const INVALID_FILE: &str = "Preferences are invalid. Using defaults.";
const NEWER_FILE: &str = "Preferences are from a newer version. Using defaults.";
const READ_FAILED: &str = "Could not read preferences. Using defaults.";
const VOLUME_FALLBACK: &str = "Preview volume setting is invalid. Using the default.";
const DAG_WORKERS_FALLBACK: &str = "Audio graph worker count is invalid. Using the default.";
const THEME_FALLBACK: &str = "Theme settings are invalid. Using defaults.";
const DOCK_FALLBACK: &str = "Dock layout settings are invalid. Using defaults.";
const EXTENSIONS_FALLBACK: &str = "Extension settings are invalid. Using defaults.";
const TOP_BAR_INVALID: &str = "The top bar setting is not a list of command names.";
const PIANO_TOOLBAR_INVALID: &str = "The piano roll tools setting is not a list of command names.";
const SAVE_FAILED: &str = "Preferences not saved. Make the shortcuts folder writable.";
const SAVE_CHANGED: &str = "Preferences changed on disk, not saved.";
const SAVE_INVALID_VOLUME: &str =
    "Could not save preferences. Preview volume must be between -48 and 0 dB.";
const SAVE_INVALID_DAG_WORKERS: &str =
    "Could not save preferences. Audio graph worker count is out of range.";
const SAVE_INVALID_THEME: &str =
    "Could not save preferences. Theme settings contain invalid values.";
const SAVE_INVALID_DOCK: &str =
    "Could not save preferences. Dock layout settings contain invalid values.";
const SAVE_TOO_LARGE: &str = "Could not save preferences. The file exceeds 64 KiB.";
const BACKUP_FULL: &str = "Preferences not saved. Delete preferences.json.bad files.";
const BACKUP_FAILED: &str = "Could not save preferences. Could not back up the original file.";

const THEME_KNOWN_KEYS: &[&str] = &[
    "preset",
    "control_style",
    "ambient_backdrop",
    "lch_adjust",
    "radius_scale",
    "material_policy",
    "custom_theme_id",
    "token_overrides",
];
const DOCK_KNOWN_KEYS: &[&str] = &["layout", "edit_layout", "pinned_toolbar_actions"];
const EXTENSION_KNOWN_KEYS: &[&str] = &["auto_reload", "entries"];
const PLUGINS_KNOWN_KEYS: &[&str] = &["clap_search_paths", "include_default_clap_paths"];
const PLUGINS_FALLBACK: &str = "Plugin settings are invalid. Using defaults.";

type JsonFields = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReadError {
    Invalid,
    Newer,
    Io,
}

impl ReadError {
    fn notice(self) -> String {
        match self {
            Self::Invalid => INVALID_FILE,
            Self::Newer => NEWER_FILE,
            Self::Io => READ_FAILED,
        }
        .to_owned()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreviewVolumePreference {
    Db(f32),
    Off,
}

impl Default for PreviewVolumePreference {
    fn default() -> Self {
        Self::Db(0.0)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePresetPreference {
    #[default]
    Day,
    Night,
    Meadow,
    Tide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlStylePreference {
    #[default]
    Auto,
    #[serde(alias = "paper")]
    Glaze,
    #[serde(alias = "meadow")]
    Letterpress,
    #[serde(alias = "tide")]
    Frost,
    #[serde(alias = "moonlit")]
    Anodized,
}

impl ControlStylePreference {
    pub const fn into_override(self) -> Option<ControlCraft> {
        match self {
            Self::Auto => None,
            Self::Glaze => Some(ControlCraft::Glaze),
            Self::Letterpress => Some(ControlCraft::Letterpress),
            Self::Frost => Some(ControlCraft::Frost),
            Self::Anodized => Some(ControlCraft::Anodized),
        }
    }

    pub const fn from_override(craft: Option<ControlCraft>) -> Self {
        match craft {
            None => Self::Auto,
            Some(ControlCraft::Glaze) => Self::Glaze,
            Some(ControlCraft::Letterpress) => Self::Letterpress,
            Some(ControlCraft::Frost) => Self::Frost,
            Some(ControlCraft::Anodized) => Self::Anodized,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmbientBackdropModePreference {
    /// Uses each preset's curated default (`Calm` ocean waves on Tide, `Static` on Day/Night/Meadow).
    #[default]
    Auto,
    Off,
    Static,
    Calm,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LchAdjustPreference {
    pub lightness_delta: f32,
    pub chroma_scale: f32,
    pub hue_shift_deg: f32,
}

impl Default for LchAdjustPreference {
    fn default() -> Self {
        Self {
            lightness_delta: 0.0,
            chroma_scale: 1.0,
            hue_shift_deg: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialPolicyPreference {
    /// D29: theme-scoped glass/blur; opaque by default (`false`).
    pub allow_glass_blur: bool,
    pub blur_radius: f32,
    pub paper_grain: f32,
}

impl Default for MaterialPolicyPreference {
    fn default() -> Self {
        Self {
            allow_glass_blur: false,
            blur_radius: 0.0,
            paper_grain: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemePreferences {
    pub preset: ThemePresetPreference,
    pub control_style: ControlStylePreference,
    /// Outer shell ambient backdrop mode (`Auto` defaults to `Calm` on Tide and `Static` on other presets).
    #[serde(default)]
    pub ambient_backdrop: AmbientBackdropModePreference,
    pub lch_adjust: LchAdjustPreference,
    /// D33: corner radius multiplier, default `1.0`.
    pub radius_scale: f32,
    /// D29: material policy, opaque by default.
    pub material_policy: MaterialPolicyPreference,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_theme_id: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub token_overrides: BTreeMap<String, String>,
}

impl Default for ThemePreferences {
    fn default() -> Self {
        Self {
            preset: ThemePresetPreference::Day,
            control_style: ControlStylePreference::Auto,
            ambient_backdrop: AmbientBackdropModePreference::Auto,
            lch_adjust: LchAdjustPreference::default(),
            radius_scale: 1.0,
            material_policy: MaterialPolicyPreference::default(),
            custom_theme_id: None,
            token_overrides: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockAxisPreference {
    #[default]
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockSplitSizePreference {
    FixedFirst(f32),
    FixedSecond(f32),
    Ratio(f32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DockNodeSnapshot {
    Center {
        id: u32,
    },
    Leaf {
        id: u32,
        #[serde(default)]
        tabs: Vec<String>,
        #[serde(default)]
        active: usize,
        #[serde(default)]
        min_width: f32,
        #[serde(default)]
        min_height: f32,
        #[serde(default)]
        collapsed: bool,
    },
    Split {
        id: u32,
        axis: DockAxisPreference,
        size: DockSplitSizePreference,
        first: Box<DockNodeSnapshot>,
        second: Box<DockNodeSnapshot>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockLayoutSnapshot {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<DockNodeSnapshot>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<DockLayoutSnapshot>,
    pub edit_layout: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pinned_toolbar_actions: Vec<String>,
}

impl DockPreferences {
    pub fn deduped_pinned_actions(&self) -> Vec<String> {
        first_occurrences(self.pinned_toolbar_actions.clone())
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionTier {
    #[default]
    ThemeData,
    SandboxedUi,
    Trusted,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionTrustGrant {
    pub granted_tier: ExtensionTier,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub capabilities: BTreeSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_digest: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionEntryPreference {
    pub enabled: bool,
    pub tier: ExtensionTier,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust: Option<ExtensionTrustGrant>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionPreferences {
    pub auto_reload: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: BTreeMap<String, ExtensionEntryPreference>,
}

impl ExtensionPreferences {
    pub fn is_enabled(&self, ext_id: &str) -> bool {
        self.entries.get(ext_id).is_some_and(|entry| entry.enabled)
    }

    pub fn set_enabled(&mut self, ext_id: impl Into<String>, enabled: bool) {
        self.entries.entry(ext_id.into()).or_default().enabled = enabled;
    }

    pub fn grant_trust(&mut self, ext_id: impl Into<String>, grant: ExtensionTrustGrant) {
        self.entries.entry(ext_id.into()).or_default().trust = Some(grant);
    }

    pub fn revoke_trust(&mut self, ext_id: &str) {
        if let Some(entry) = self.entries.get_mut(ext_id) {
            entry.trust = None;
        }
    }

    pub fn enabled_ids(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter_map(|(id, entry)| entry.enabled.then_some(id.as_str()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginsPreferences {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clap_search_paths: Vec<PathBuf>,
    pub include_default_clap_paths: bool,
}

impl Default for PluginsPreferences {
    fn default() -> Self {
        Self {
            clap_search_paths: Vec::new(),
            include_default_clap_paths: true,
        }
    }
}

#[derive(Clone, Debug)]
struct SectionPreservation<T> {
    unknown: JsonFields,
    pristine: Option<(T, String)>,
}

impl<T> Default for SectionPreservation<T> {
    fn default() -> Self {
        Self {
            unknown: JsonFields::new(),
            pristine: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Preferences {
    pub preview_volume: PreviewVolumePreference,
    pub dag_workers: usize,
    pub theme: ThemePreferences,
    pub dock: DockPreferences,
    pub extensions: ExtensionPreferences,
    pub plugins: PluginsPreferences,
    preview_fields: JsonFields,
    theme_section: SectionPreservation<ThemePreferences>,
    dock_section: SectionPreservation<DockPreferences>,
    extensions_section: SectionPreservation<ExtensionPreferences>,
    plugins_section: SectionPreservation<PluginsPreferences>,
    ui_locations: JsonFields,
    unknown_fields: JsonFields,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            preview_volume: PreviewVolumePreference::default(),
            dag_workers: DEFAULT_DAG_WORKERS,
            theme: ThemePreferences::default(),
            dock: DockPreferences::default(),
            extensions: ExtensionPreferences::default(),
            plugins: PluginsPreferences::default(),
            preview_fields: JsonFields::new(),
            theme_section: SectionPreservation::default(),
            dock_section: SectionPreservation::default(),
            extensions_section: SectionPreservation::default(),
            plugins_section: SectionPreservation::default(),
            ui_locations: JsonFields::new(),
            unknown_fields: JsonFields::new(),
        }
    }
}

impl PartialEq for Preferences {
    fn eq(&self, other: &Self) -> bool {
        self.preview_volume == other.preview_volume
            && self.dag_workers == other.dag_workers
            && self.theme == other.theme
            && self.dock == other.dock
            && self.extensions == other.extensions
            && self.plugins == other.plugins
            && self.preview_fields == other.preview_fields
            && self.theme_section.unknown == other.theme_section.unknown
            && self.dock_section.unknown == other.dock_section.unknown
            && self.extensions_section.unknown == other.extensions_section.unknown
            && self.plugins_section.unknown == other.plugins_section.unknown
            && self.ui_locations == other.ui_locations
            && self.unknown_fields == other.unknown_fields
    }
}

struct Decoded {
    preferences: Preferences,
    volume_fallback: bool,
    dag_workers_fallback: bool,
    theme_fallback: bool,
    dock_fallback: bool,
    extensions_fallback: bool,
    plugins_fallback: bool,
}

impl Decoded {
    fn into_loaded(self) -> (Preferences, Vec<String>) {
        let mut notices = Vec::new();
        if self.volume_fallback {
            notices.push(VOLUME_FALLBACK.to_owned());
        }
        if self.dag_workers_fallback {
            notices.push(DAG_WORKERS_FALLBACK.to_owned());
        }
        if self.theme_fallback {
            notices.push(THEME_FALLBACK.to_owned());
        }
        if self.dock_fallback {
            notices.push(DOCK_FALLBACK.to_owned());
        }
        if self.extensions_fallback {
            notices.push(EXTENSIONS_FALLBACK.to_owned());
        }
        if self.plugins_fallback {
            notices.push(PLUGINS_FALLBACK.to_owned());
        }
        (self.preferences, notices)
    }
}

pub fn preferences_path() -> Option<PathBuf> {
    crate::shortcut_path().map(|path| path.with_file_name("preferences.json"))
}

impl Preferences {
    pub fn load(path: impl AsRef<Path>) -> (Self, Vec<String>) {
        let path = path.as_ref();
        let loaded = path_metadata(path)
            .map_err(|_| ReadError::Io)
            .and_then(|metadata| read_preferences(path, metadata.as_ref()));
        match loaded {
            Ok(decoded) => {
                decoded.map_or_else(|| (Self::default(), Vec::new()), Decoded::into_loaded)
            }
            Err(error) => (Self::default(), vec![error.notice()]),
        }
    }

    pub fn theme(&self) -> &ThemePreferences {
        &self.theme
    }

    pub fn dag_workers(&self) -> usize {
        self.dag_workers.clamp(1, MAX_DAG_WORKERS)
    }

    pub fn set_dag_workers(&mut self, workers: usize) -> usize {
        let clamped = workers.clamp(1, MAX_DAG_WORKERS);
        self.dag_workers = clamped;
        clamped
    }

    pub fn set_theme(&mut self, theme: ThemePreferences) {
        self.theme = theme;
    }

    pub fn dock(&self) -> &DockPreferences {
        &self.dock
    }

    pub fn set_dock(&mut self, dock: DockPreferences) {
        self.dock = dock;
    }

    pub fn extensions(&self) -> &ExtensionPreferences {
        &self.extensions
    }

    pub fn set_extensions(&mut self, extensions: ExtensionPreferences) {
        self.extensions = extensions;
    }

    pub fn plugins(&self) -> &PluginsPreferences {
        &self.plugins
    }

    pub fn set_plugins(&mut self, plugins: PluginsPreferences) {
        self.plugins = plugins;
    }

    pub fn notes_tools_hidden(&self) -> Result<Vec<String>, String> {
        read_ids(&self.ui_locations, "piano_toolbar", "hidden")
            .map(Option::unwrap_or_default)
            .map_err(|_| PIANO_TOOLBAR_INVALID.to_owned())
    }

    pub fn set_notes_tools_hidden(&mut self, ids: &[String]) {
        write_ids(
            &mut self.ui_locations,
            "piano_toolbar",
            "hidden",
            Some(ids).filter(|ids| !ids.is_empty()),
        );
    }

    pub fn top_bar_pins(&self) -> Result<Option<Vec<String>>, String> {
        read_ids(&self.ui_locations, "top_bar", "pinned")
            .map(|ids| ids.map(first_occurrences))
            .map_err(|_| TOP_BAR_INVALID.to_owned())
    }

    pub fn set_top_bar_pins(&mut self, ids: Option<&[String]>) {
        write_ids(&mut self.ui_locations, "top_bar", "pinned", ids);
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let data = encode_preferences(self)?;
        let original = path_metadata(path).map_err(|_| SAVE_FAILED)?;
        let archive_original = match read_preferences(path, original.as_ref()) {
            Ok(_) => false,
            Err(ReadError::Invalid | ReadError::Newer) => true,
            Err(ReadError::Io) => return Err(SAVE_FAILED.to_owned()),
        };
        write_preferences(path, data.as_bytes(), original.as_ref(), archive_original)
            .map_err(str::to_owned)
    }
}

fn decode_preferences(data: &[u8]) -> Result<Decoded, ReadError> {
    if data.len() > LIMIT {
        return Err(ReadError::Invalid);
    }
    let input = std::str::from_utf8(data).map_err(|_| ReadError::Invalid)?;
    let mut unknown_fields = parse_object(input)?;
    let version = unknown_fields.remove("version").ok_or(ReadError::Invalid)?;
    match serde_json::from_str::<u64>(&version).map_err(|_| ReadError::Invalid)? {
        VERSION => {}
        version if version > VERSION => return Err(ReadError::Newer),
        _ => return Err(ReadError::Invalid),
    }

    let ui_locations = take_object(&mut unknown_fields, "ui_locations")?;
    let (preview_volume, preview_fields, volume_fallback) = take_volume(&mut unknown_fields);
    let (dag_workers, dag_workers_fallback) = take_dag_workers(&mut unknown_fields);
    let (theme, theme_section, theme_fallback) = take_section(
        &mut unknown_fields,
        "theme",
        THEME_KNOWN_KEYS,
        sanitize_theme,
    );
    let (dock, dock_section, dock_fallback) =
        take_section(&mut unknown_fields, "dock", DOCK_KNOWN_KEYS, sanitize_dock);
    let (extensions, extensions_section, extensions_fallback) = take_section(
        &mut unknown_fields,
        "extensions",
        EXTENSION_KNOWN_KEYS,
        sanitize_extensions,
    );
    let (plugins, plugins_section, plugins_fallback) = take_section(
        &mut unknown_fields,
        "plugins",
        PLUGINS_KNOWN_KEYS,
        sanitize_plugins,
    );
    Ok(Decoded {
        preferences: Preferences {
            preview_volume,
            dag_workers,
            theme,
            dock,
            extensions,
            plugins,
            preview_fields,
            theme_section,
            dock_section,
            extensions_section,
            plugins_section,
            ui_locations,
            unknown_fields,
        },
        volume_fallback,
        dag_workers_fallback,
        theme_fallback,
        dock_fallback,
        extensions_fallback,
        plugins_fallback,
    })
}

fn read_ids(
    locations: &JsonFields,
    member: &str,
    key: &str,
) -> Result<Option<Vec<String>>, ReadError> {
    let Some(raw) = locations.get(member) else {
        return Ok(None);
    };
    parse_object(raw)?
        .get(key)
        .map(|ids| serde_json::from_str(ids).map_err(|_| ReadError::Invalid))
        .transpose()
}

fn write_ids(
    locations: &mut JsonFields,
    member: &str,
    key: &str,
    ids: Option<&[String]>,
) -> Option<()> {
    let mut fields = locations
        .get(member)
        .and_then(|raw| parse_object(raw).ok())
        .unwrap_or_default();
    match ids {
        Some(ids) => {
            fields.insert(key.to_owned(), serde_json::to_string(ids).ok()?);
        }
        None => {
            fields.remove(key);
        }
    }
    if fields.is_empty() {
        locations.remove(member);
    } else {
        locations.insert(member.to_owned(), encode_object(&[], &fields).ok()?);
    }
    Some(())
}

fn first_occurrences(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn take_dag_workers(fields: &mut JsonFields) -> (usize, bool) {
    let Some(raw) = fields.remove("dag_workers") else {
        return (DEFAULT_DAG_WORKERS, false);
    };
    match serde_json::from_str::<usize>(&raw) {
        Ok(workers) if (1..=MAX_DAG_WORKERS).contains(&workers) => (workers, false),
        _ => (DEFAULT_DAG_WORKERS, true),
    }
}

fn take_volume(fields: &mut JsonFields) -> (PreviewVolumePreference, JsonFields, bool) {
    let Some(raw) = fields.remove("preview_volume") else {
        return (PreviewVolumePreference::default(), JsonFields::new(), false);
    };
    let Ok(mut members) = parse_object(&raw) else {
        return (PreviewVolumePreference::default(), JsonFields::new(), true);
    };
    let db = take_field::<f64>(&mut members, "db")
        .ok()
        .and_then(clamped_preview_db);
    let off = take_field::<bool>(&mut members, "off").ok();
    match (db, off) {
        (Some(_), Some(true)) => (PreviewVolumePreference::Off, members, false),
        (Some(db), Some(false)) => (PreviewVolumePreference::Db(db), members, false),
        _ => (PreviewVolumePreference::default(), members, true),
    }
}

fn clamped_preview_db(db: f64) -> Option<f32> {
    const TOLERANCE: f64 = 1e-6;
    (-48.0 - TOLERANCE..=TOLERANCE)
        .contains(&db)
        .then(|| db.clamp(-48.0, 0.0) as f32 + 0.0)
}

fn take_section<T: DeserializeOwned + Default + Clone>(
    fields: &mut JsonFields,
    key: &str,
    known_keys: &[&str],
    sanitize: fn(&T) -> Option<T>,
) -> (T, SectionPreservation<T>, bool) {
    let Some(raw) = fields.remove(key) else {
        return (T::default(), SectionPreservation::default(), false);
    };
    let Ok(mut members) = parse_object(&raw) else {
        return (T::default(), SectionPreservation::default(), true);
    };
    let mut known = JsonFields::new();
    for &known_key in known_keys {
        if let Some(value) = members.remove(known_key) {
            known.insert(known_key.to_owned(), value);
        }
    }
    let decoded = encode_object(&[], &known)
        .ok()
        .and_then(|json| serde_json::from_str::<T>(&json).ok())
        .and_then(|value| sanitize(&value));
    match decoded {
        Some(value) => (
            value.clone(),
            SectionPreservation {
                unknown: members,
                pristine: Some((value, raw)),
            },
            false,
        ),
        None => (
            T::default(),
            SectionPreservation {
                unknown: members,
                pristine: None,
            },
            true,
        ),
    }
}

fn encode_section<T: Serialize + Default + PartialEq>(
    value: &T,
    section: &SectionPreservation<T>,
    sanitize: fn(&T) -> Option<T>,
    invalid_error: &'static str,
) -> Result<Option<String>, &'static str> {
    let sanitized = sanitize(value).ok_or(invalid_error)?;
    if let Some((decoded, raw)) = &section.pristine {
        if &sanitized == decoded {
            return Ok(Some(raw.clone()));
        }
    }
    if sanitized == T::default() && section.unknown.is_empty() {
        return Ok(None);
    }
    let serialized = serde_json::to_string(&sanitized).map_err(|_| SAVE_FAILED)?;
    let known = parse_object(&serialized).map_err(|_| SAVE_FAILED)?;
    let pairs: Vec<(&str, &str)> = known
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    encode_object(&pairs, &section.unknown).map(Some)
}

fn sanitize_finite_in_range(value: f32, min: f32, max: f32) -> Option<f32> {
    (value.is_finite() && (min..=max).contains(&value)).then_some(value + 0.0)
}

fn sanitize_theme(theme: &ThemePreferences) -> Option<ThemePreferences> {
    Some(ThemePreferences {
        preset: theme.preset,
        control_style: theme.control_style,
        ambient_backdrop: theme.ambient_backdrop,
        lch_adjust: LchAdjustPreference {
            lightness_delta: sanitize_finite_in_range(
                theme.lch_adjust.lightness_delta,
                -0.25,
                0.25,
            )?,
            chroma_scale: sanitize_finite_in_range(theme.lch_adjust.chroma_scale, 0.0, 1.5)?,
            hue_shift_deg: sanitize_finite_in_range(theme.lch_adjust.hue_shift_deg, -180.0, 180.0)?,
        },
        radius_scale: sanitize_finite_in_range(theme.radius_scale, 0.0, 2.0)?,
        material_policy: MaterialPolicyPreference {
            allow_glass_blur: theme.material_policy.allow_glass_blur,
            blur_radius: sanitize_finite_in_range(theme.material_policy.blur_radius, 0.0, 64.0)?,
            paper_grain: sanitize_finite_in_range(theme.material_policy.paper_grain, 0.0, 1.0)?,
        },
        custom_theme_id: theme.custom_theme_id.clone(),
        token_overrides: theme.token_overrides.clone(),
    })
}

fn sanitize_dock_node(node: &DockNodeSnapshot, depth: usize) -> Option<DockNodeSnapshot> {
    const MAX_DOCK_DEPTH: usize = 64;
    if depth > MAX_DOCK_DEPTH {
        return None;
    }
    match node {
        DockNodeSnapshot::Center { id } => Some(DockNodeSnapshot::Center { id: *id }),
        DockNodeSnapshot::Leaf {
            id,
            tabs,
            active,
            min_width,
            min_height,
            collapsed,
        } => {
            if !min_width.is_finite()
                || *min_width < 0.0
                || !min_height.is_finite()
                || *min_height < 0.0
            {
                return None;
            }
            Some(DockNodeSnapshot::Leaf {
                id: *id,
                tabs: tabs.clone(),
                active: *active,
                min_width: *min_width + 0.0,
                min_height: *min_height + 0.0,
                collapsed: *collapsed,
            })
        }
        DockNodeSnapshot::Split {
            id,
            axis,
            size,
            first,
            second,
        } => {
            let size = match *size {
                DockSplitSizePreference::FixedFirst(px) => {
                    if !px.is_finite() || px < 0.0 {
                        return None;
                    }
                    DockSplitSizePreference::FixedFirst(px + 0.0)
                }
                DockSplitSizePreference::FixedSecond(px) => {
                    if !px.is_finite() || px < 0.0 {
                        return None;
                    }
                    DockSplitSizePreference::FixedSecond(px + 0.0)
                }
                DockSplitSizePreference::Ratio(ratio) => {
                    DockSplitSizePreference::Ratio(sanitize_finite_in_range(ratio, 0.0, 1.0)?)
                }
            };
            Some(DockNodeSnapshot::Split {
                id: *id,
                axis: *axis,
                size,
                first: Box::new(sanitize_dock_node(first, depth + 1)?),
                second: Box::new(sanitize_dock_node(second, depth + 1)?),
            })
        }
    }
}

fn sanitize_dock(dock: &DockPreferences) -> Option<DockPreferences> {
    let layout = match &dock.layout {
        Some(snapshot) => Some(DockLayoutSnapshot {
            version: snapshot.version,
            root: match &snapshot.root {
                Some(root) => Some(sanitize_dock_node(root, 0)?),
                None => None,
            },
        }),
        None => None,
    };
    Some(DockPreferences {
        layout,
        edit_layout: dock.edit_layout,
        pinned_toolbar_actions: dock.pinned_toolbar_actions.clone(),
    })
}

#[allow(clippy::unnecessary_wraps)]
fn sanitize_extensions(extensions: &ExtensionPreferences) -> Option<ExtensionPreferences> {
    Some(extensions.clone())
}

#[allow(clippy::unnecessary_wraps)]
fn sanitize_plugins(plugins: &PluginsPreferences) -> Option<PluginsPreferences> {
    Some(plugins.clone())
}

fn encode_preferences(preferences: &Preferences) -> Result<String, &'static str> {
    if !(1..=MAX_DAG_WORKERS).contains(&preferences.dag_workers) {
        return Err(SAVE_INVALID_DAG_WORKERS);
    }
    let (db, off) = match preferences.preview_volume {
        PreviewVolumePreference::Db(db) => (
            clamped_preview_db(f64::from(db)).ok_or(SAVE_INVALID_VOLUME)?,
            "false",
        ),
        PreviewVolumePreference::Off => (0.0, "true"),
    };
    let db = serde_json::to_string(&db).map_err(|_| SAVE_FAILED)?;
    let preview = encode_object(&[("db", &db), ("off", off)], &preferences.preview_fields)?;
    let locations = encode_object(&[], &preferences.ui_locations)?;
    let theme = encode_section(
        &preferences.theme,
        &preferences.theme_section,
        sanitize_theme,
        SAVE_INVALID_THEME,
    )?;
    let dock = encode_section(
        &preferences.dock,
        &preferences.dock_section,
        sanitize_dock,
        SAVE_INVALID_DOCK,
    )?;
    let extensions = encode_section(
        &preferences.extensions,
        &preferences.extensions_section,
        sanitize_extensions,
        SAVE_FAILED,
    )?;
    let plugins = encode_section(
        &preferences.plugins,
        &preferences.plugins_section,
        sanitize_plugins,
        SAVE_FAILED,
    )?;
    let version = VERSION.to_string();
    let dag_workers_str = preferences.dag_workers.to_string();
    let mut known: Vec<(&str, &str)> = vec![
        ("version", &version),
        ("preview_volume", &preview),
        ("ui_locations", &locations),
    ];
    if preferences.dag_workers != DEFAULT_DAG_WORKERS {
        known.push(("dag_workers", &dag_workers_str));
    }
    if let Some(theme) = theme.as_deref() {
        known.push(("theme", theme));
    }
    if let Some(dock) = dock.as_deref() {
        known.push(("dock", dock));
    }
    if let Some(extensions) = extensions.as_deref() {
        known.push(("extensions", extensions));
    }
    if let Some(plugins) = plugins.as_deref() {
        known.push(("plugins", plugins));
    }
    let data = encode_object(&known, &preferences.unknown_fields)?;
    if data.len() > LIMIT {
        return Err(SAVE_TOO_LARGE);
    }
    Ok(data)
}

fn take_object(fields: &mut JsonFields, key: &str) -> Result<JsonFields, ReadError> {
    fields
        .remove(key)
        .map_or_else(|| Ok(JsonFields::new()), |value| parse_object(&value))
}

fn take_field<T: DeserializeOwned + Default>(
    fields: &mut JsonFields,
    key: &str,
) -> Result<T, ReadError> {
    fields.remove(key).map_or_else(
        || Ok(T::default()),
        |value| serde_json::from_str(&value).map_err(|_| ReadError::Invalid),
    )
}

fn parse_object(input: &str) -> Result<JsonFields, ReadError> {
    let mut rest = input
        .trim_matches(JSON_WHITESPACE)
        .strip_prefix('{')
        .and_then(|input| input.strip_suffix('}'))
        .ok_or(ReadError::Invalid)?
        .trim_start_matches(JSON_WHITESPACE);
    let mut fields = JsonFields::new();
    if rest.is_empty() {
        return Ok(fields);
    }
    loop {
        let (key, after_key) = parse_prefix::<String>(rest)?;
        let value = after_key
            .trim_start_matches(JSON_WHITESPACE)
            .strip_prefix(':')
            .ok_or(ReadError::Invalid)?
            .trim_start_matches(JSON_WHITESPACE);
        let (_, after_value) = parse_prefix::<IgnoredAny>(value)?;
        let raw_value = &value[..value.len() - after_value.len()];
        if fields.insert(key, raw_value.to_owned()).is_some() {
            return Err(ReadError::Invalid);
        }
        rest = after_value.trim_start_matches(JSON_WHITESPACE);
        if rest.is_empty() {
            return Ok(fields);
        }
        rest = rest.strip_prefix(',').ok_or(ReadError::Invalid)?;
    }
}

fn parse_prefix<T: DeserializeOwned>(input: &str) -> Result<(T, &str), ReadError> {
    let mut stream = serde_json::Deserializer::from_str(input).into_iter::<T>();
    let value = stream
        .next()
        .ok_or(ReadError::Invalid)?
        .map_err(|_| ReadError::Invalid)?;
    Ok((value, &input[stream.byte_offset()..]))
}

fn encode_object(known: &[(&str, &str)], unknown: &JsonFields) -> Result<String, &'static str> {
    let mut data = String::from("{");
    for (key, value) in known.iter().copied().chain(
        unknown
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    ) {
        if data.len() > 1 {
            data.push(',');
        }
        data.push_str(&serde_json::to_string(key).map_err(|_| SAVE_FAILED)?);
        data.push(':');
        data.push_str(value);
    }
    data.push('}');
    Ok(data)
}

fn path_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_preferences(
    path: &Path,
    metadata: Option<&Metadata>,
) -> Result<Option<Decoded>, ReadError> {
    let Some(metadata) = metadata else {
        return Ok(None);
    };
    if !metadata.is_file() {
        return Err(ReadError::Io);
    }
    if metadata.len() > LIMIT as u64 {
        return Err(ReadError::Invalid);
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(|_| ReadError::Io)?
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| ReadError::Io)?;
    decode_preferences(&data).map(Some)
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    options.open(path)
}

fn temporary_file(directory: &Path) -> io::Result<(File, PathBuf)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = directory.join(format!(
            ".purloom-preferences-{}-{serial}.tmp",
            std::process::id()
        ));
        match create_private_file(&temp) {
            Ok(file) => return Ok((file, temp)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

fn ensure_unchanged(path: &Path, original: Option<&Metadata>) -> Result<(), &'static str> {
    let current = path_metadata(path).map_err(|_| SAVE_FAILED)?;
    match (original, current) {
        (None, None) => Ok(()),
        (Some(original), Some(current)) if current.is_file() => {
            #[cfg(unix)]
            if (original.dev(), original.ino(), original.mode())
                != (current.dev(), current.ino(), current.mode())
            {
                return Err(SAVE_CHANGED);
            }
            if original.len() != current.len()
                || original.modified().map_err(|_| SAVE_FAILED)?
                    != current.modified().map_err(|_| SAVE_FAILED)?
            {
                return Err(SAVE_CHANGED);
            }
            Ok(())
        }
        _ => Err(SAVE_CHANGED),
    }
}

fn write_preferences(
    path: &Path,
    data: &[u8],
    original: Option<&Metadata>,
    archive_original: bool,
) -> Result<(), &'static str> {
    let directory = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(directory).map_err(|_| SAVE_FAILED)?;
    let (mut file, temp) = temporary_file(directory).map_err(|_| SAVE_FAILED)?;
    let result = (|| {
        file.write_all(data).map_err(|_| SAVE_FAILED)?;
        #[cfg(unix)]
        if let Some(original) = original {
            file.set_permissions(original.permissions())
                .map_err(|_| SAVE_FAILED)?;
        }
        file.sync_all().map_err(|_| SAVE_FAILED)?;
        drop(file);
        if let Some(original) = original.filter(|_| archive_original) {
            backup_preferences(path, directory, original)?;
        }
        ensure_unchanged(path, original)?;
        fs::rename(&temp, path).map_err(|_| SAVE_FAILED)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn backup_path(path: &Path, slot: usize) -> PathBuf {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".bad");
    if slot > 0 {
        backup.push(format!(".{slot}"));
    }
    PathBuf::from(backup)
}

fn backup_preferences(
    path: &Path,
    directory: &Path,
    original: &Metadata,
) -> Result<(), &'static str> {
    ensure_unchanged(path, Some(original))?;
    for slot in 0..BACKUP_LIMIT {
        let backup = backup_path(path, slot);
        if path_metadata(&backup).map_err(|_| BACKUP_FAILED)?.is_none()
            && copy_backup(path, directory, &backup, original)?
        {
            return Ok(());
        }
        if backup_matches(path, &backup, original.len()).unwrap_or(false) {
            return Ok(());
        }
    }
    Err(BACKUP_FULL)
}

fn backup_matches(path: &Path, backup: &Path, len: u64) -> io::Result<bool> {
    if !path_metadata(backup)?.is_some_and(|metadata| metadata.is_file() && metadata.len() == len) {
        return Ok(false);
    }
    let mut original = File::open(path)?;
    let mut previous = File::open(backup)?;
    let (mut left, mut right) = ([0; 8192], [0; 8192]);
    let mut remaining = len;
    while remaining > 0 {
        let chunk = remaining.min(left.len() as u64) as usize;
        original.read_exact(&mut left[..chunk])?;
        previous.read_exact(&mut right[..chunk])?;
        if left[..chunk] != right[..chunk] {
            return Ok(false);
        }
        remaining -= chunk as u64;
    }
    Ok(true)
}

fn copy_backup(
    path: &Path,
    directory: &Path,
    backup: &Path,
    original: &Metadata,
) -> Result<bool, &'static str> {
    let (file, temp) = temporary_file(directory).map_err(|_| BACKUP_FAILED)?;
    let result = (|| {
        fs::copy(path, &temp).map_err(|_| BACKUP_FAILED)?;
        file.sync_all().map_err(|_| BACKUP_FAILED)?;
        drop(file);
        ensure_unchanged(path, Some(original))?;
        match create_private_file(backup) {
            Ok(reservation) => drop(reservation),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
            Err(_) => return Err(BACKUP_FAILED),
        }
        fs::rename(&temp, backup).map_err(|_| {
            let _ = fs::remove_file(backup);
            BACKUP_FAILED
        })?;
        Ok(true)
    })();
    if result != Ok(true) {
        let _ = fs::remove_file(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(data: &[u8]) -> Result<Preferences, ReadError> {
        decode_preferences(data).map(|decoded| decoded.preferences)
    }

    #[test]
    fn decodes_default_volume_and_distinct_off_position() {
        assert_eq!(decoded(br#"{"version":1}"#), Ok(Preferences::default()));
        let mut preferences = Preferences::default();
        for volume in [
            PreviewVolumePreference::Db(-48.0),
            PreviewVolumePreference::Off,
        ] {
            preferences.preview_volume = volume;
            let data = encode_preferences(&preferences).unwrap();
            assert_eq!(decoded(data.as_bytes()), Ok(preferences.clone()));
        }
    }

    #[test]
    fn rejects_invalid_known_fields() {
        for db in ["NaN", "-inf"] {
            let data = format!(r#"{{"version":1,"preview_volume":{{"db":{db}}}}}"#);
            assert_eq!(decoded(data.as_bytes()), Err(ReadError::Invalid));
        }
        for input in [
            br#"{"version":1,"version":1}"#.as_slice(),
            br#"{"version":1,"ui_locations":[]}"#,
            br#"{"version":1,}"#,
        ] {
            assert_eq!(decoded(input), Err(ReadError::Invalid));
        }
        for db in [-49.0, 1.0, f32::NEG_INFINITY, f32::INFINITY, f32::NAN] {
            let preferences = Preferences {
                preview_volume: PreviewVolumePreference::Db(db),
                ..Preferences::default()
            };
            assert_eq!(encode_preferences(&preferences), Err(SAVE_INVALID_VOLUME));
        }
    }

    #[test]
    fn a_bad_volume_member_falls_back_alone() {
        for volume in [
            r#"{"db":-48.0000011}"#,
            r#"{"db":0.0000011}"#,
            r#"{"db":1e999}"#,
            r#"{"db":null}"#,
            r#"{"off":null}"#,
            r#"[-12.0]"#,
        ] {
            let data = format!(r#"{{"version":1,"preview_volume":{volume},"extra":1}}"#);
            let decoded = decode_preferences(data.as_bytes()).unwrap();
            assert!(decoded.volume_fallback, "{volume}");
            assert_eq!(
                decoded.preferences.preview_volume,
                PreviewVolumePreference::Db(0.0)
            );
            assert!(decoded.preferences.unknown_fields.contains_key("extra"));
        }
    }

    #[test]
    fn clamps_db_values_within_one_micro_decibel_of_the_range() {
        for (db, expected) in [
            ("-48.000000000000001", -48.0),
            ("-48.000001", -48.0),
            ("0.000001", 0.0),
        ] {
            let data = format!(r#"{{"version":1,"preview_volume":{{"db":{db}}}}}"#);
            assert_eq!(
                decoded(data.as_bytes()).unwrap().preview_volume,
                PreviewVolumePreference::Db(expected)
            );
        }
        let near_zero = Preferences {
            preview_volume: PreviewVolumePreference::Db(0.0000005),
            ..Preferences::default()
        };
        let encoded = encode_preferences(&near_zero).unwrap();
        assert_eq!(decoded(encoded.as_bytes()), Ok(Preferences::default()));
    }

    #[test]
    fn save_aborts_if_a_newer_file_is_published_after_its_initial_read() {
        struct TestDirectory(PathBuf);

        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "purloom-preferences-concurrent-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        let directory = TestDirectory(directory);
        let path = directory.0.join("preferences.json");
        let replacement = directory.0.join("replacement.json");
        let newer = br#"{"version":2,"ui_locations":{"top_bar":["save"]}}"#;
        let older = br#"{"version":1}"#;
        let data = encode_preferences(&Preferences::default()).unwrap();

        for initial in [None, Some(older.as_slice())] {
            if let Some(bytes) = initial {
                fs::write(&path, bytes).unwrap();
            }
            let original = path_metadata(&path).unwrap();
            assert!(read_preferences(&path, original.as_ref()).is_ok());

            fs::write(&replacement, newer).unwrap();
            fs::rename(&replacement, &path).unwrap();
            assert_eq!(
                write_preferences(&path, data.as_bytes(), original.as_ref(), false),
                Err(SAVE_CHANGED)
            );
            assert_eq!(fs::read(&path).unwrap(), newer.as_slice());
            assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
            fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn preserves_unknown_json_values_without_rounding() {
        let unknown = r#"[1e999, 123456789123456789123456789, {"label": "\u0061"}]"#;
        let input = format!(r#"{{"version":1,"unknown":{unknown}}}"#);
        let mut preferences = decoded(input.as_bytes()).unwrap();
        preferences.preview_volume = PreviewVolumePreference::Db(-12.0);
        let encoded = encode_preferences(&preferences).unwrap();
        assert!(encoded.contains(&format!(r#""unknown":{unknown}"#)));
        assert_eq!(decoded(encoded.as_bytes()), Ok(preferences));
    }

    #[test]
    fn serde_default_populates_theme_dock_and_extension_schemas_from_empty_json() {
        let theme: ThemePreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(theme, ThemePreferences::default());
        assert_eq!(theme.preset, ThemePresetPreference::Day);
        assert_eq!(theme.control_style, ControlStylePreference::Auto);
        assert_eq!(theme.radius_scale, 1.0);
        assert!(!theme.material_policy.allow_glass_blur);
        assert_eq!(theme.material_policy.blur_radius, 0.0);

        let dock: DockPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(dock, DockPreferences::default());
        assert!(!dock.edit_layout);
        assert!(dock.layout.is_none());
        assert!(dock.pinned_toolbar_actions.is_empty());

        let ext: ExtensionPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(ext, ExtensionPreferences::default());
        assert!(!ext.auto_reload);
        assert!(ext.entries.is_empty());

        // Partial objects fill omitted fields via #[serde(default)].
        let partial_theme: ThemePreferences =
            serde_json::from_str(r#"{"preset":"night","lch_adjust":{"lightness_delta":0.1}}"#)
                .unwrap();
        assert_eq!(partial_theme.preset, ThemePresetPreference::Night);
        assert_eq!(partial_theme.lch_adjust.lightness_delta, 0.1);
        assert_eq!(partial_theme.lch_adjust.chroma_scale, 1.0);
        assert_eq!(partial_theme.radius_scale, 1.0);
        assert!(!partial_theme.material_policy.allow_glass_blur);
    }

    #[test]
    fn known_key_tables_match_all_serialized_fields_of_r2_schemas() {
        let mut token_overrides = BTreeMap::new();
        token_overrides.insert("control/fill".to_owned(), "#112233".to_owned());
        let full_theme = ThemePreferences {
            preset: ThemePresetPreference::Tide,
            control_style: ControlStylePreference::Glaze,
            ambient_backdrop: AmbientBackdropModePreference::Calm,
            lch_adjust: LchAdjustPreference {
                lightness_delta: -0.05,
                chroma_scale: 1.1,
                hue_shift_deg: 15.0,
            },
            radius_scale: 1.25,
            material_policy: MaterialPolicyPreference {
                allow_glass_blur: true,
                blur_radius: 12.0,
                paper_grain: 0.2,
            },
            custom_theme_id: Some("custom.ocean".to_owned()),
            token_overrides,
        };
        let theme_fields = parse_object(&serde_json::to_string(&full_theme).unwrap()).unwrap();
        for key in theme_fields.keys() {
            assert!(
                THEME_KNOWN_KEYS.contains(&key.as_str()),
                "missing theme key {key}"
            );
        }

        let full_dock = DockPreferences {
            layout: Some(DockLayoutSnapshot {
                version: 1,
                root: Some(DockNodeSnapshot::Center { id: 1 }),
            }),
            edit_layout: true,
            pinned_toolbar_actions: vec!["save_project".to_owned()],
        };
        let dock_fields = parse_object(&serde_json::to_string(&full_dock).unwrap()).unwrap();
        for key in dock_fields.keys() {
            assert!(
                DOCK_KNOWN_KEYS.contains(&key.as_str()),
                "missing dock key {key}"
            );
        }

        let mut full_ext = ExtensionPreferences {
            auto_reload: true,
            entries: BTreeMap::new(),
        };
        full_ext.set_enabled("acme.meters", true);
        let ext_fields = parse_object(&serde_json::to_string(&full_ext).unwrap()).unwrap();
        for key in ext_fields.keys() {
            assert!(
                EXTENSION_KNOWN_KEYS.contains(&key.as_str()),
                "missing extension key {key}"
            );
        }
    }

    #[test]
    fn r2_theme_dock_and_extension_preferences_round_trip_losslessly() {
        let mut prefs = Preferences::default();
        prefs.set_theme(ThemePreferences {
            preset: ThemePresetPreference::Meadow,
            control_style: ControlStylePreference::Letterpress,
            ambient_backdrop: AmbientBackdropModePreference::Static,
            lch_adjust: LchAdjustPreference {
                lightness_delta: 0.05,
                chroma_scale: 0.9,
                hue_shift_deg: -12.0,
            },
            radius_scale: 1.15,
            material_policy: MaterialPolicyPreference {
                allow_glass_blur: true,
                blur_radius: 10.0,
                paper_grain: 0.15,
            },
            custom_theme_id: Some("ext.studio.meadow_plus".to_owned()),
            token_overrides: BTreeMap::from([("footer/bg".to_owned(), "#ECE8DF".to_owned())]),
        });
        prefs.set_dock(DockPreferences {
            layout: Some(DockLayoutSnapshot {
                version: 1,
                root: Some(DockNodeSnapshot::Split {
                    id: 1,
                    axis: DockAxisPreference::Horizontal,
                    size: DockSplitSizePreference::FixedFirst(272.0),
                    first: Box::new(DockNodeSnapshot::Leaf {
                        id: 2,
                        tabs: vec!["inspector".to_owned()],
                        active: 0,
                        min_width: 200.0,
                        min_height: 120.0,
                        collapsed: false,
                    }),
                    second: Box::new(DockNodeSnapshot::Center { id: 3 }),
                }),
            }),
            edit_layout: true,
            pinned_toolbar_actions: vec![
                "save_project".to_owned(),
                "toggle_edit_layout".to_owned(),
                "open_preferences".to_owned(),
            ],
        });
        let mut ext = ExtensionPreferences {
            auto_reload: true,
            entries: BTreeMap::new(),
        };
        ext.entries.insert(
            "acme.theme_pack".to_owned(),
            ExtensionEntryPreference {
                enabled: true,
                tier: ExtensionTier::ThemeData,
                source_path: None,
                trust: None,
            },
        );
        ext.entries.insert(
            "acme.meter_bridge".to_owned(),
            ExtensionEntryPreference {
                enabled: true,
                tier: ExtensionTier::SandboxedUi,
                source_path: Some("/opt/exts/meter".to_owned()),
                trust: Some(ExtensionTrustGrant {
                    granted_tier: ExtensionTier::SandboxedUi,
                    capabilities: BTreeSet::from([
                        "ui.widgets".to_owned(),
                        "ui.commands".to_owned(),
                    ]),
                    verified_digest: Some("sha256:abcdef".to_owned()),
                }),
            },
        );
        ext.entries.insert(
            "local.dev_panel".to_owned(),
            ExtensionEntryPreference {
                enabled: false,
                tier: ExtensionTier::Trusted,
                source_path: Some("/tmp/dev_panel".to_owned()),
                trust: Some(ExtensionTrustGrant {
                    granted_tier: ExtensionTier::Trusted,
                    capabilities: BTreeSet::from(["fs.local_reload".to_owned()]),
                    verified_digest: None,
                }),
            },
        );
        assert!(ext.is_enabled("acme.meter_bridge"));
        assert!(!ext.is_enabled("local.dev_panel"));
        assert_eq!(ext.enabled_ids().count(), 2);
        prefs.set_extensions(ext);

        let encoded = encode_preferences(&prefs).unwrap();
        let reloaded = decode_preferences(encoded.as_bytes()).unwrap();
        assert!(!reloaded.volume_fallback);
        assert!(!reloaded.theme_fallback);
        assert!(!reloaded.dock_fallback);
        assert!(!reloaded.extensions_fallback);
        assert_eq!(reloaded.preferences, prefs);
        // Re-encoding loaded preferences produces stable bytes.
        assert_eq!(encode_preferences(&reloaded.preferences).unwrap(), encoded);
    }

    #[test]
    fn preserves_legacy_unknown_theme_keys_before_and_after_theme_edits() {
        let input = br#"{"version":1,"theme":{"accent": "\u0061", "contrast": 1.234567890123456789},"preview_volume":{"db":-15.0,"off":false}}"#;
        let loaded = decode_preferences(input).unwrap();
        assert!(!loaded.theme_fallback);
        assert_eq!(loaded.preferences.theme, ThemePreferences::default());

        // Editing only preview_volume keeps raw theme JSON verbatim.
        let mut untouched_theme = loaded.preferences.clone();
        untouched_theme.preview_volume = PreviewVolumePreference::Db(-6.0);
        let encoded_untouched = encode_preferences(&untouched_theme).unwrap();
        assert!(encoded_untouched
            .contains(r#""theme":{"accent": "\u0061", "contrast": 1.234567890123456789}"#));

        // Editing theme.preset still preserves unknown subkeys without rounding or unescaping.
        let mut edited_theme = loaded.preferences;
        edited_theme.theme.preset = ThemePresetPreference::Night;
        edited_theme.theme.control_style = ControlStylePreference::Anodized;
        let encoded_edited = encode_preferences(&edited_theme).unwrap();
        assert!(encoded_edited.contains(r#""preset":"night""#));
        assert!(encoded_edited.contains(r#""accent":"\u0061""#));
        assert!(encoded_edited.contains(r#""contrast":1.234567890123456789"#));
        assert_eq!(decoded(encoded_edited.as_bytes()), Ok(edited_theme));
    }

    #[test]
    fn invalid_theme_dock_or_extension_sections_fall_back_independently() {
        let input = br##"{"version":1,"preview_volume":{"db":-9.0,"off":false},"theme":{"preset":"unknown_preset","future_color":"#123"},"dock":42,"extensions":["bad"],"extra":99}"##;
        let loaded = decode_preferences(input).unwrap();
        assert!(!loaded.volume_fallback);
        assert!(loaded.theme_fallback);
        assert!(loaded.dock_fallback);
        assert!(loaded.extensions_fallback);
        assert_eq!(
            loaded.preferences.preview_volume,
            PreviewVolumePreference::Db(-9.0)
        );
        assert_eq!(loaded.preferences.theme, ThemePreferences::default());
        assert_eq!(loaded.preferences.dock, DockPreferences::default());
        assert_eq!(
            loaded.preferences.extensions,
            ExtensionPreferences::default()
        );
        assert!(loaded.preferences.unknown_fields.contains_key("extra"));
        assert!(loaded
            .preferences
            .theme_section
            .unknown
            .contains_key("future_color"));

        let (_, notices) = loaded.into_loaded();
        assert_eq!(
            notices,
            vec![THEME_FALLBACK, DOCK_FALLBACK, EXTENSIONS_FALLBACK]
        );

        // Out-of-range or NaN values are rejected on save.
        let mut bad_theme = Preferences::default();
        bad_theme.theme.radius_scale = f32::NAN;
        assert_eq!(encode_preferences(&bad_theme), Err(SAVE_INVALID_THEME));

        let mut bad_dock = Preferences::default();
        bad_dock.dock.layout = Some(DockLayoutSnapshot {
            version: 1,
            root: Some(DockNodeSnapshot::Split {
                id: 1,
                axis: DockAxisPreference::Horizontal,
                size: DockSplitSizePreference::Ratio(1.5),
                first: Box::new(DockNodeSnapshot::Center { id: 2 }),
                second: Box::new(DockNodeSnapshot::Center { id: 3 }),
            }),
        });
        assert_eq!(encode_preferences(&bad_dock), Err(SAVE_INVALID_DOCK));
    }

    #[test]
    fn dag_workers_defaults_clamps_round_trips_and_falls_back_on_invalid_json() {
        let mut prefs = Preferences::default();
        assert_eq!(prefs.dag_workers(), 1);
        assert_eq!(prefs.set_dag_workers(0), 1);
        assert_eq!(prefs.set_dag_workers(MAX_DAG_WORKERS + 8), MAX_DAG_WORKERS);
        assert_eq!(prefs.set_dag_workers(4), 4);
        assert_eq!(prefs.dag_workers(), 4);

        let encoded = encode_preferences(&prefs).unwrap();
        let reloaded = decode_preferences(encoded.as_bytes()).unwrap();
        assert!(!reloaded.dag_workers_fallback);
        assert_eq!(reloaded.preferences, prefs);

        let invalid = decode_preferences(br#"{"version":1,"dag_workers":0}"#).unwrap();
        assert!(invalid.dag_workers_fallback);
        assert_eq!(invalid.preferences.dag_workers(), 1);

        let bad_range = Preferences {
            dag_workers: 0,
            ..Preferences::default()
        };
        assert_eq!(
            encode_preferences(&bad_range),
            Err(SAVE_INVALID_DAG_WORKERS)
        );
    }

    #[test]
    fn ambient_backdrop_defaults_backwards_compatibly_and_round_trips() {
        let legacy = decode_preferences(
            br#"{"version":1,"theme":{"preset":"tide","control_style":"tide"}}"#,
        )
        .unwrap();
        assert!(!legacy.theme_fallback);
        assert_eq!(legacy.preferences.theme.preset, ThemePresetPreference::Tide);
        assert_eq!(
            legacy.preferences.theme.control_style,
            ControlStylePreference::Frost
        );
        assert_eq!(
            legacy.preferences.theme.ambient_backdrop,
            AmbientBackdropModePreference::Auto
        );

        for (raw, expected) in [
            ("paper", ControlStylePreference::Glaze),
            ("meadow", ControlStylePreference::Letterpress),
            ("tide", ControlStylePreference::Frost),
            ("moonlit", ControlStylePreference::Anodized),
            ("auto", ControlStylePreference::Auto),
            ("glaze", ControlStylePreference::Glaze),
            ("letterpress", ControlStylePreference::Letterpress),
            ("frost", ControlStylePreference::Frost),
            ("anodized", ControlStylePreference::Anodized),
        ] {
            let json = format!(r#"{{"version":1,"theme":{{"control_style":"{raw}"}}}}"#);
            let parsed = decode_preferences(json.as_bytes()).unwrap();
            assert!(!parsed.theme_fallback, "failed alias {raw}");
            assert_eq!(parsed.preferences.theme.control_style, expected);
        }

        for mode in [
            AmbientBackdropModePreference::Off,
            AmbientBackdropModePreference::Static,
            AmbientBackdropModePreference::Calm,
        ] {
            let mut prefs = Preferences::default();
            prefs.theme.ambient_backdrop = mode;
            let encoded = encode_preferences(&prefs).unwrap();
            let reloaded = decode_preferences(encoded.as_bytes()).unwrap();
            assert!(!reloaded.theme_fallback);
            assert_eq!(reloaded.preferences.theme.ambient_backdrop, mode);
        }
    }
}
