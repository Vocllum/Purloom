use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_audio_io::atomic_write_bytes;
use purloom_core::{AssetStatus, Command as CoreCommand, EdgeFadeMode, EdgeFades, TrackId};
use purloom_engine::{ClickMix, ClickRoute, PluginDescriptor, PluginStatus, WorkerFence};
use purloom_features::{
    ClapPluginEntryVm, ClapPluginStatusVm, SettingsDialogVm, ShortcutEntryVm, V2Action,
};
use purloom_plugin_host::{
    OutOfProcessWorkerProbe, PluginProbeBackend, PluginScanCache, PluginScanner, QuarantineReason,
    ScanReport, ScannerConfig,
};
use purloom_ui_core::{
    load_backdrop_image_file, resolve_safe_pack_image_path, AmbientMode, BackdropFit,
    BackdropShaderKind, BackdropShaderParams, BackdropSpec, ControlCraft, CuratedThemeKind,
    Key as UiKey, LoadedThemePack, Modifiers, PaletteOverrides, ThemeId, ThemeManifest, ThemePack,
    WorkspaceMsg, THEME_PACK_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};

use crate::audio::{enumerate_output_devices, DeviceListing};
use crate::editor::{
    shortcut_path, ActionChord, ActionId, ActionKey, ActionRegistry, ActionScope, ActionTrigger,
};
use crate::preferences::{
    preferences_path, AmbientBackdropModePreference, ControlStylePreference, Preferences,
    ThemePresetPreference,
};
use crate::studio::{
    project_dir_of_journal, resolve_project_dir, RecoveryProbe, RecoverySnapshotInfo, Request,
    Studio,
};

use super::V2Controller;

const V2_SETTINGS_FILENAME: &str = "v2-settings.json";
const CLAP_CACHE_FILENAME: &str = "clap-scan-cache.bin";
const MAX_SETTINGS_FILE_BYTES: u64 = 128 * 1024;
const AUTOSAVE_INTERVALS_SECS: &[u32] = &[30, 60, 120, 300];
const COUNT_IN_OPTIONS: &[u8] = &[0, 1, 2, 4, 8];
const METRONOME_ROUTINGS: &[&str] = &["Master", "Cue Bus", "Master + Cue"];

/// Persistent v2 preferences profile (synchronized with `preferences.json` and `v2-settings.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct V2SettingsProfile {
    pub autosave_enabled: bool,
    pub autosave_interval_secs: u32,
    pub auto_recovery_enabled: bool,
    pub welcome_on_startup: bool,
    pub default_clip_fades: bool,
    pub default_fade_ms: f32,
    pub audio_driver: String,
    pub output_device: String,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub metronome_volume_db: f32,
    pub metronome_muted: bool,
    pub metronome_routing: String,
    pub count_in_bars: u8,
    pub dag_workers: usize,
    pub theme: ThemeId,
    pub control_craft: Option<ControlCraft>,
    pub custom_theme_id: Option<String>,
    pub custom_theme_path: Option<PathBuf>,
    pub ambient_mode: AmbientMode,
    pub reduced_motion: bool,
    pub reduce_transparency: bool,
    pub clap_search_paths: Vec<PathBuf>,
    pub include_default_clap_paths: bool,
    pub pinned_actions: Vec<String>,
    pub inspector_sections: [bool; 4],
    pub inspector_collapsed: bool,
}

impl Default for V2SettingsProfile {
    fn default() -> Self {
        let default_driver = if cfg!(target_os = "windows") {
            "WASAPI"
        } else if cfg!(target_os = "macos") {
            "CoreAudio"
        } else {
            "ALSA"
        };
        Self {
            autosave_enabled: true,
            autosave_interval_secs: 60,
            auto_recovery_enabled: true,
            welcome_on_startup: true,
            default_clip_fades: true,
            default_fade_ms: 2.0,
            audio_driver: default_driver.to_owned(),
            output_device: "System Default Output".to_owned(),
            sample_rate: 48_000,
            buffer_size: 256,
            metronome_volume_db: -6.0,
            metronome_muted: false,
            metronome_routing: "Master".to_owned(),
            count_in_bars: 1,
            dag_workers: 1,
            theme: ThemeId::Day,
            control_craft: None,
            custom_theme_id: None,
            custom_theme_path: None,
            ambient_mode: AmbientMode::Calm,
            reduced_motion: false,
            reduce_transparency: false,
            clap_search_paths: Vec::new(),
            include_default_clap_paths: true,
            pinned_actions: purloom_ui_core::workspace::default_pinned_actions(),
            inspector_sections: [true; 4],
            inspector_collapsed: false,
        }
    }
}

impl V2SettingsProfile {
    pub(super) fn copy_theme_from(&mut self, other: &Self) {
        self.theme = other.theme;
        self.custom_theme_id.clone_from(&other.custom_theme_id);
        self.custom_theme_path.clone_from(&other.custom_theme_path);
    }

    fn click_db(&self) -> f32 {
        if self.metronome_volume_db.is_finite() {
            self.metronome_volume_db.clamp(-48.0, 0.0)
        } else {
            -6.0
        }
    }

    pub(super) fn click_mix(&self) -> ClickMix {
        let gain = if self.metronome_muted {
            0.0
        } else {
            0.2 * 10.0_f32.powf((self.click_db() + 6.0) / 20.0)
        };
        let route = match self.metronome_routing.trim() {
            "Cue Bus" => ClickRoute::Cue,
            "Master + Cue" => ClickRoute::Both,
            _ => ClickRoute::Master,
        };
        ClickMix { gain, route }
    }

    pub fn sanitized(mut self) -> Self {
        self.autosave_interval_secs = self.autosave_interval_secs.clamp(15, 3600);
        self.default_fade_ms = if self.default_fade_ms.is_finite() {
            self.default_fade_ms.clamp(0.0, 50.0)
        } else {
            2.0
        };
        self.sample_rate = self.sample_rate.clamp(22_050, 384_000);
        self.buffer_size = self.buffer_size.clamp(32, 4_096);
        self.metronome_volume_db = self.click_db();
        self.count_in_bars = self.count_in_bars.min(8);
        self.dag_workers = self.dag_workers.clamp(1, purloom_engine::MAX_DAG_WORKERS);
        if self.audio_driver.trim().is_empty() {
            self.audio_driver = "Null".to_owned();
        }
        if self.output_device.trim().is_empty() {
            self.output_device = "System Default Output".to_owned();
        }
        self.metronome_routing = METRONOME_ROUTINGS
            .iter()
            .copied()
            .find(|&route| route == self.metronome_routing.trim())
            .unwrap_or("Master")
            .to_owned();
        if self
            .custom_theme_id
            .as_deref()
            .is_some_and(|s| s.trim().is_empty())
        {
            self.custom_theme_id = None;
        }
        if self
            .custom_theme_path
            .as_deref()
            .is_some_and(|p| p.as_os_str().is_empty())
        {
            self.custom_theme_path = None;
        }
        self
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("cannot stat {}: {e}", path.display())),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        if meta.len() > MAX_SETTINGS_FILE_BYTES {
            return Err(format!("{} exceeds size limit", path.display()));
        }
        let raw = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let parsed: Self = serde_json::from_slice(&raw)
            .map_err(|e| format!("malformed settings JSON at {}: {e}", path.display()))?;
        Ok(parsed.sanitized())
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
        }
        let clean = self.clone().sanitized();
        let bytes = serde_json::to_vec_pretty(&clean)
            .map_err(|e| format!("failed to serialize settings: {e}"))?;
        atomic_write_bytes(path, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedClapSlotMeta {
    pub slot_id: u64,
    pub device_id: Option<u64>,
    pub track_id: TrackId,
    pub plugin_name: String,
    pub stable_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostedClapSlotReport {
    pub slot_id: u64,
    pub device_id: Option<u64>,
    pub track_id: TrackId,
    pub plugin_name: String,
    pub stable_id: String,
    pub vendor: String,
    pub version: String,
    pub path: PathBuf,
    pub status: PluginStatus,
    pub generation: u64,
    pub auto_bypassed: bool,
    pub fault_count: u64,
    pub is_vst3: bool,
    pub reconnect_from_saved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutRowData {
    pub action_id: String,
    pub label: String,
    pub group: String,
    pub scope: &'static str,
    pub binding: String,
    pub customized: bool,
    pub conflict: Option<String>,
}

/// Self-contained runtime state for v2 Settings, Keymaps, Recovery Auto-Save, and CLAP Management.
pub struct V2SettingsRuntime {
    pub profile: V2SettingsProfile,
    pub registry: ActionRegistry,
    pub prefs_path: Option<PathBuf>,
    pub v2_settings_path: Option<PathBuf>,
    pub shortcuts_path: Option<PathBuf>,
    pub scan_cache_path: Option<PathBuf>,
    pub scan_cache: PluginScanCache,
    pub last_scan_report: Option<ScanReport>,
    pub last_scan_error: Option<String>,
    pub hosted_slots: BTreeMap<u64, HostedClapSlotMeta>,
}

enum PluginRootsWrite {
    Saved,
    Refreshed,
}

pub(super) struct PluginFolderTicket {
    epoch: u64,
    roots: Vec<PathBuf>,
    defaults: bool,
}

enum PluginFolderChoice {
    Existing(usize),
    New(PathBuf),
}

pub(super) struct PluginFolderReply {
    ticket: PluginFolderTicket,
    choice: Result<Option<PluginFolderChoice>, String>,
}

impl PluginFolderTicket {
    pub(super) fn resolve(self, result: Result<Option<PathBuf>, String>) -> PluginFolderReply {
        let choice = result.and_then(|picked| {
            picked
                .map(|path| validate_plugin_folder(&self.roots, path))
                .transpose()
        });
        PluginFolderReply {
            ticket: self,
            choice,
        }
    }
}

fn validate_plugin_folder(roots: &[PathBuf], path: PathBuf) -> Result<PluginFolderChoice, String> {
    const INVALID: &str = "请选择可读取的插件文件夹，不要选择整个磁盘。";
    const ENCODING: &str = "插件目录无法保存为 UTF-8，请选择其他目录。";
    if !path.is_absolute() || path.parent().is_none() {
        return Err(INVALID.into());
    }
    if path.to_str().is_none() {
        return Err(ENCODING.into());
    }
    let canonical = fs::canonicalize(&path).map_err(|_| INVALID)?;
    if canonical.to_str().is_none() {
        return Err(ENCODING.into());
    }
    if canonical.parent().is_none() || fs::read_dir(&canonical).is_err() {
        return Err(INVALID.into());
    }
    if let Some(index) = roots.iter().position(|existing| {
        existing == &path || fs::canonicalize(existing).is_ok_and(|known| known == canonical)
    }) {
        Ok(PluginFolderChoice::Existing(index))
    } else {
        Ok(PluginFolderChoice::New(path))
    }
}

impl Default for V2SettingsRuntime {
    fn default() -> Self {
        let prefs_path = preferences_path();
        let v2_settings_path = prefs_path
            .as_ref()
            .map(|p| p.with_file_name(V2_SETTINGS_FILENAME));
        let shortcuts_path = shortcut_path();
        let scan_cache_path = prefs_path
            .as_ref()
            .map(|p| p.with_file_name(CLAP_CACHE_FILENAME));

        let mut profile = v2_settings_path
            .as_deref()
            .and_then(|p| V2SettingsProfile::load_from_path(p).ok())
            .unwrap_or_default();

        if let Some(pp) = prefs_path.as_deref() {
            let (prefs, _) = Preferences::load(pp);
            sync_profile_from_preferences(&mut profile, &prefs);
        }

        let mut registry = ActionRegistry::builtins();
        if let Some(sp) = shortcuts_path.as_deref() {
            let _ = registry.load_shortcuts_into(sp);
        }

        let scan_cache = scan_cache_path
            .as_deref()
            .and_then(|p| PluginScanCache::load_or_default(p).ok())
            .unwrap_or_default();

        Self {
            profile,
            registry,
            prefs_path,
            v2_settings_path,
            shortcuts_path,
            scan_cache_path,
            scan_cache,
            last_scan_report: None,
            last_scan_error: None,
            hosted_slots: BTreeMap::new(),
        }
    }
}

impl V2SettingsRuntime {
    /// Creates a completely in-memory runtime with no disk persistence paths (ideal for headless tests).
    pub fn in_memory() -> Self {
        Self {
            profile: V2SettingsProfile::default(),
            registry: ActionRegistry::builtins(),
            prefs_path: None,
            v2_settings_path: None,
            shortcuts_path: None,
            scan_cache_path: None,
            scan_cache: PluginScanCache::default(),
            last_scan_report: None,
            last_scan_error: None,
            hosted_slots: BTreeMap::new(),
        }
    }

    /// Creates an isolated runtime rooted inside `dir` (ideal for tests and sandboxed sessions).
    pub fn in_directory(dir: &Path) -> Self {
        let prefs_path = Some(dir.join("preferences.json"));
        let v2_settings_path = Some(dir.join(V2_SETTINGS_FILENAME));
        let shortcuts_path = Some(dir.join("shortcuts.json"));
        let scan_cache_path = Some(dir.join(CLAP_CACHE_FILENAME));

        let mut profile = v2_settings_path
            .as_deref()
            .and_then(|p| V2SettingsProfile::load_from_path(p).ok())
            .unwrap_or_default();
        if let Some(pp) = prefs_path.as_deref() {
            let (prefs, _) = Preferences::load(pp);
            sync_profile_from_preferences(&mut profile, &prefs);
        }

        let mut registry = ActionRegistry::builtins();
        if let Some(sp) = shortcuts_path.as_deref() {
            let _ = registry.load_shortcuts_into(sp);
        }
        let scan_cache = scan_cache_path
            .as_deref()
            .and_then(|p| PluginScanCache::load_or_default(p).ok())
            .unwrap_or_default();

        Self {
            profile,
            registry,
            prefs_path,
            v2_settings_path,
            shortcuts_path,
            scan_cache_path,
            scan_cache,
            last_scan_report: None,
            last_scan_error: None,
            hosted_slots: BTreeMap::new(),
        }
    }

    pub fn themes_dir(&self) -> Option<PathBuf> {
        self.prefs_path
            .as_deref()
            .and_then(|p| p.parent().map(|d| d.join("themes")))
            .or_else(|| preferences_path().and_then(|p| p.parent().map(|d| d.join("themes"))))
    }

    fn settings_lease(
        path: Option<&Path>,
    ) -> Result<Option<crate::lifecycle::recovery::SettingsLease>, String> {
        path.map(|target| {
            let dir = target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            crate::lifecycle::recovery::acquire_settings_lease(dir)
        })
        .transpose()
    }

    // Keep live state independent of unrelated changes in other windows.
    fn latest_profile(&self) -> Result<V2SettingsProfile, String> {
        if let Some(path) = self.v2_settings_path.as_deref() {
            match fs::symlink_metadata(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return V2SettingsProfile::load_from_path(path),
            }
        }
        Ok(self.profile.clone())
    }

    fn edit_local_profile(
        &self,
        change: impl FnOnce(&mut V2SettingsProfile),
    ) -> Result<V2SettingsProfile, String> {
        let _lease = Self::settings_lease(self.v2_settings_path.as_deref())?;
        let mut next = self.latest_profile()?;
        change(&mut next);
        if let Some(path) = &self.v2_settings_path {
            next.save_to_path(path)?;
        }
        Ok(next)
    }

    fn update_shortcuts(
        &mut self,
        change: impl FnOnce(&mut ActionRegistry) -> Result<(), String>,
    ) -> Result<(), String> {
        let path = self.shortcuts_path.as_deref();
        let _lease = Self::settings_lease(path)?;
        let mut next = self.registry.clone();
        if let Some(path) = path {
            if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
                return Err("快捷键配置不是普通文件。".into());
            }
            next.load_shortcuts_into(path).map_err(|e| e.to_string())?;
        }
        change(&mut next)?;
        if let Some(path) = path {
            next.save_shortcuts(path).map_err(|e| e.to_string())?;
        }
        self.registry = next;
        Ok(())
    }

    fn plugin_write_base(&self) -> Result<(Option<Preferences>, V2SettingsProfile), String> {
        if let Some(target) = self.prefs_path.as_deref() {
            let (prefs, notices) = Preferences::load(target);
            if !notices.is_empty() {
                return Err("无法完整读取现有偏好设置，未覆盖原文件。".into());
            }
            let mut current = self.profile.clone();
            if target.is_file() {
                current
                    .clap_search_paths
                    .clone_from(&prefs.plugins().clap_search_paths);
                current.include_default_clap_paths = prefs.plugins().include_default_clap_paths;
            }
            return Ok((Some(prefs), current));
        }
        if let Some(target) = self.v2_settings_path.as_deref() {
            if target.try_exists().map_err(|e| e.to_string())? {
                return Ok((None, V2SettingsProfile::load_from_path(target)?));
            }
        }
        Ok((None, self.profile.clone()))
    }

    fn persist_plugin_roots(
        &mut self,
        paths: Vec<PathBuf>,
        defaults: bool,
    ) -> Result<PluginRootsWrite, String> {
        let _lease = Self::settings_lease(
            self.prefs_path
                .as_deref()
                .or(self.v2_settings_path.as_deref()),
        )?;
        let (prefs, mut current) = self.plugin_write_base()?;
        let outcome = if current.clap_search_paths != self.profile.clap_search_paths
            || current.include_default_clap_paths != self.profile.include_default_clap_paths
        {
            PluginRootsWrite::Refreshed
        } else {
            current.clap_search_paths = paths;
            current.include_default_clap_paths = defaults;
            if let Some((target, mut prefs)) = self.prefs_path.as_deref().zip(prefs) {
                let mut plugins = prefs.plugins().clone();
                plugins
                    .clap_search_paths
                    .clone_from(&current.clap_search_paths);
                plugins.include_default_clap_paths = defaults;
                prefs.set_plugins(plugins);
                prefs.save(target)?;
            } else if let Some(target) = self.v2_settings_path.as_deref() {
                current.save_to_path(target)?;
            }
            PluginRootsWrite::Saved
        };
        self.profile.clap_search_paths = current.clap_search_paths;
        self.profile.include_default_clap_paths = current.include_default_clap_paths;
        self.last_scan_report = None;
        self.last_scan_error = None;
        Ok(outcome)
    }

    fn save_output_preferences(
        &mut self,
        driver: Option<String>,
        output_device: Option<String>,
        sample_rate: Option<u32>,
        buffer_size: Option<u32>,
    ) -> Result<(), String> {
        let next = self.edit_local_profile(|next| {
            if let Some(driver) = driver.filter(|s| !s.trim().is_empty()) {
                next.audio_driver = driver.trim().to_owned();
            }
            if let Some(device) = output_device.filter(|s| !s.trim().is_empty()) {
                next.output_device = device.trim().to_owned();
            }
            if let Some(rate) = sample_rate {
                next.sample_rate = rate.clamp(22_050, 384_000);
            }
            if let Some(frames) = buffer_size {
                next.buffer_size = frames.clamp(32, 4_096);
            }
        })?;
        self.profile.audio_driver = next.audio_driver;
        self.profile.output_device = next.output_device;
        self.profile.sample_rate = next.sample_rate;
        self.profile.buffer_size = next.buffer_size;
        Ok(())
    }

    pub fn persist_profile(&self) -> Result<(), String> {
        self.persist_fields(|disk, local| {
            let original = std::mem::replace(disk, local.clone());
            // Output preferences and view-local fields have dedicated writers.
            disk.audio_driver = original.audio_driver;
            disk.output_device = original.output_device;
            disk.sample_rate = original.sample_rate;
            disk.buffer_size = original.buffer_size;
            disk.count_in_bars = original.count_in_bars;
            disk.inspector_sections = original.inspector_sections;
            disk.inspector_collapsed = original.inspector_collapsed;
        })
    }

    fn persist_fields(
        &self,
        edit: impl FnOnce(&mut V2SettingsProfile, &V2SettingsProfile),
    ) -> Result<(), String> {
        let _lease = Self::settings_lease(
            self.prefs_path
                .as_deref()
                .or(self.v2_settings_path.as_deref()),
        )?;
        let (prefs, current) = self.plugin_write_base()?;
        let mut next = self.latest_profile()?;
        if let Some(prefs) = &prefs {
            if self.prefs_path.as_deref().is_some_and(Path::is_file) {
                sync_profile_from_preferences(&mut next, prefs);
            }
        }
        edit(&mut next, &self.profile);
        next.clap_search_paths = current.clap_search_paths;
        next.include_default_clap_paths = current.include_default_clap_paths;
        if let Some(path) = self.v2_settings_path.as_deref() {
            next.save_to_path(path)?;
        }
        if let Some((target, mut prefs)) = self.prefs_path.as_deref().zip(prefs) {
            apply_profile_to_preferences(&next, &mut prefs);
            prefs.save(target)?;
        }
        Ok(())
    }

    pub(super) fn entry_shortcut(
        &self,
        key: UiKey,
        mods: Modifiers,
    ) -> Option<purloom_features::shell::EntryShortcut> {
        use purloom_features::shell::EntryShortcut;
        let key = action_key_from_v2_key(key)?;
        let modifiers = crate::legacy_domain::Modifiers {
            shift: mods.shift,
            control: mods.ctrl,
            alt: mods.alt,
            meta: mods.meta,
        };
        [
            ("open_preferences", EntryShortcut::Preferences),
            ("open_command_bar", EntryShortcut::CommandBar),
        ]
        .into_iter()
        .find_map(|(id, entry)| {
            self.registry
                .effective_triggers(&ActionId::builtin(id))
                .iter()
                .any(|trigger| trigger.matches_key(key, cfg!(target_os = "macos"), modifiers))
                .then_some(entry)
        })
    }

    fn is_verified_for_insert(&self) -> bool {
        self.last_scan_report.is_some() && self.last_scan_error.is_none()
    }
    pub fn sync_to_vm(
        &self,
        vm: &mut purloom_features::StudioViewModel,
        hosted_reports: &[HostedClapSlotReport],
    ) {
        self.sync_plugins_and_settings(vm, hosted_reports, None, true);
    }

    pub(super) fn sync_plugins_and_settings(
        &self,
        vm: &mut purloom_features::StudioViewModel,
        hosted_reports: &[HostedClapSlotReport],
        scan: Option<InsertDestination<'_>>,
        show_listing: bool,
    ) {
        let shortcuts = self.registry.settings_shortcut_rows(|registry| {
            collect_shortcut_rows(registry, cfg!(target_os = "macos"))
                .into_iter()
                .map(|r| ShortcutEntryVm {
                    action_id: r.action_id,
                    label: r.label,
                    group: r.group,
                    scope: r.scope.to_owned(),
                    binding: r.binding,
                    customized: r.customized,
                    conflict: r.conflict,
                })
                .collect()
        });
        // A descriptor identifies a plugin, not an instance. A healthy copy on another
        // track must not hide the failed instance or capture its reload action.
        let mut clap_plugins = Vec::with_capacity(hosted_reports.len());
        for slot in hosted_reports {
            let status = match slot.status {
                PluginStatus::Crashed => ClapPluginStatusVm::Crashed {
                    slot_id: slot.slot_id,
                    generation: slot.generation,
                    detail: format!("故障次数：{}", slot.fault_count),
                },
                PluginStatus::Ready if !slot.auto_bypassed => ClapPluginStatusVm::Ready {
                    slot_id: slot.slot_id,
                    generation: slot.generation,
                },
                _ => ClapPluginStatusVm::Bypassed {
                    slot_id: slot.slot_id,
                    generation: slot.generation,
                },
            };
            let track = vm
                .tracks
                .iter()
                .enumerate()
                .find(|(_, t)| t.id == slot.track_id.0);
            let name = match track {
                Some((idx, t)) => format!("{}. {} · {}", idx + 1, t.name, slot.plugin_name),
                None => format!("轨道 {} · {}", slot.track_id.0, slot.plugin_name),
            };
            clap_plugins.push(ClapPluginEntryVm {
                stable_id: slot.stable_id.clone(),
                is_vst3: slot.is_vst3,
                reconnect_from_saved: slot.reconnect_from_saved,
                name,
                vendor: slot.vendor.clone(),
                version: slot.version.clone(),
                path: slot.path.display().to_string(),
                insert: None,
                slot_id: Some(slot.slot_id),
                status,
            });
        }
        let listing = self
            .last_scan_report
            .as_ref()
            .filter(|_| show_listing && self.last_scan_error.is_none());
        for desc in listing.into_iter().flat_map(|r| &r.verified) {
            let is_vst3 = desc.format == purloom_engine::PluginFormat::Vst3;
            let insert = scan.as_ref().and_then(|ctx| ctx.vm(desc));
            if insert.is_none()
                && hosted_reports.iter().any(|slot| {
                    slot.stable_id == desc.stable_id
                        && slot.is_vst3 == is_vst3
                        && slot.path == desc.path
                })
            {
                continue;
            }
            clap_plugins.push(ClapPluginEntryVm {
                stable_id: desc.stable_id.clone(),
                is_vst3,
                reconnect_from_saved: false,
                name: desc.name.clone(),
                vendor: desc.vendor.clone(),
                version: desc.version.clone(),
                path: desc.path.display().to_string(),
                slot_id: None,
                insert,
                status: ClapPluginStatusVm::Verified,
            });
        }
        for q in listing.into_iter().flat_map(|r| &r.quarantined) {
            clap_plugins.push(ClapPluginEntryVm {
                stable_id: String::new(),
                is_vst3: q
                    .path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("vst3")),
                reconnect_from_saved: false,
                name: q
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("已隔离的插件")
                    .to_owned(),
                vendor: String::new(),
                version: String::new(),
                path: q.path.display().to_string(),
                slot_id: None,
                insert: None,
                status: ClapPluginStatusVm::Quarantined {
                    reason: format_quarantine_reason(&q.reason),
                },
            });
        }
        clap_plugins.sort_by_key(|row| match row.status {
            ClapPluginStatusVm::Crashed { .. } | ClapPluginStatusVm::Bypassed { .. } => 0,
            ClapPluginStatusVm::Quarantined { .. } => 1,
            ClapPluginStatusVm::Ready { .. } => 2,
            ClapPluginStatusVm::Verified => 3,
        });
        let default_devs = vec!["System Default Output".to_owned()];
        vm.settings = SettingsDialogVm {
            autosave_enabled: self.profile.autosave_enabled,
            autosave_interval_secs: self.profile.autosave_interval_secs,
            auto_recovery_enabled: self.profile.auto_recovery_enabled,
            welcome_on_startup: self.profile.welcome_on_startup,
            default_clip_fades: self.profile.default_clip_fades,
            default_fade_ms: self.profile.default_fade_ms,
            driver_name: self.profile.audio_driver.clone(),
            available_drivers: available_audio_driver_names(),
            output_device: self.profile.output_device.clone(),
            available_output_devices: if vm.settings.available_output_devices.is_empty() {
                default_devs
            } else {
                vm.settings.available_output_devices.clone()
            },
            output: vm.settings.output,
            sample_rate: self.profile.sample_rate,
            buffer_size: self.profile.buffer_size,
            latency_ms: vm.latency_ms,
            metronome_volume_db: self.profile.metronome_volume_db,
            metronome_muted: self.profile.metronome_muted,
            metronome_routing: self.profile.metronome_routing.clone(),
            count_in_bars: self.profile.count_in_bars,
            dag_workers: self.profile.dag_workers,
            shortcuts,
            active_theme: self.profile.theme,
            control_craft: self.profile.control_craft,
            custom_theme_id: self.profile.custom_theme_id.clone(),
            custom_theme_name: vm.settings.custom_theme_name.clone(),
            ambient_mode: self.profile.ambient_mode,
            reduced_motion: self.profile.reduced_motion,
            reduce_transparency: self.profile.reduce_transparency,
            clap_search_paths: self
                .profile
                .clap_search_paths
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            insert_target_name: scan.as_ref().map(|ctx| ctx.track_name.to_owned()),
            include_default_clap_paths: self.profile.include_default_clap_paths,
            selected_insert: None,
            clap_scan_summary: self.scan_summary(),
            scan_pending: false,
            plugin_job_pending: false,
            clap_plugins,
        };
    }

    pub fn scan_summary(&self) -> Option<String> {
        if let Some(err) = &self.last_scan_error {
            return Some(format!("扫描失败，请检查目录和读取权限：{err}"));
        }
        if let Some(report) = &self.last_scan_report {
            return Some(format!(
                "已验证 {} · 已隔离 {} · 复用缓存 {}",
                report.verified.len(),
                report.quarantined.len(),
                report.cache_hits_verified + report.cache_hits_quarantined
            ));
        }
        let (verified, quarantined) = self.scan_cache.entries().values().fold(
            (0usize, 0usize),
            |(ok, bad), entry| match entry {
                purloom_plugin_host::CacheEntry::Verified(record) => {
                    (ok + record.descriptors.len(), bad)
                }
                purloom_plugin_host::CacheEntry::Quarantined { .. } => (ok, bad + 1),
            },
        );
        if verified > 0 || quarantined > 0 {
            Some(format!(
                "上次缓存：{verified} 个插件 · {quarantined} 个隔离 · 请重新扫描"
            ))
        } else {
            None
        }
    }
}

fn sync_profile_from_preferences(profile: &mut V2SettingsProfile, prefs: &Preferences) {
    profile.dag_workers = prefs.dag_workers();
    profile.clap_search_paths = prefs.plugins().clap_search_paths.clone();
    profile.include_default_clap_paths = prefs.plugins().include_default_clap_paths;
    let t = prefs.theme();
    profile.theme = match t.preset {
        ThemePresetPreference::Day => ThemeId::Day,
        ThemePresetPreference::Night => ThemeId::Night,
        ThemePresetPreference::Meadow => ThemeId::Meadow,
        ThemePresetPreference::Tide => ThemeId::Tide,
    };
    profile.control_craft = t.control_style.into_override();
    if t.custom_theme_id.is_some() {
        profile.custom_theme_id = t.custom_theme_id.clone();
    }
    profile.ambient_mode = match t.ambient_backdrop {
        AmbientBackdropModePreference::Off => AmbientMode::Off,
        AmbientBackdropModePreference::Static => AmbientMode::Static,
        AmbientBackdropModePreference::Auto | AmbientBackdropModePreference::Calm => {
            AmbientMode::Calm
        }
    };
    let pinned = prefs.dock().deduped_pinned_actions();
    if !pinned.is_empty() {
        profile.pinned_actions = pinned;
    }
}

fn apply_profile_to_preferences(profile: &V2SettingsProfile, prefs: &mut Preferences) {
    let _ = prefs.set_dag_workers(profile.dag_workers);
    let mut plugins = prefs.plugins().clone();
    plugins.clap_search_paths = profile.clap_search_paths.clone();
    plugins.include_default_clap_paths = profile.include_default_clap_paths;
    prefs.set_plugins(plugins);

    let mut theme = prefs.theme().clone();
    match profile.theme {
        ThemeId::Day => {
            theme.preset = ThemePresetPreference::Day;
            theme.custom_theme_id = None;
        }
        ThemeId::Night => {
            theme.preset = ThemePresetPreference::Night;
            theme.custom_theme_id = None;
        }
        ThemeId::Meadow => {
            theme.preset = ThemePresetPreference::Meadow;
            theme.custom_theme_id = None;
        }
        ThemeId::Tide => {
            theme.preset = ThemePresetPreference::Tide;
            theme.custom_theme_id = None;
        }
    }
    theme.control_style = ControlStylePreference::from_override(profile.control_craft);
    theme.custom_theme_id = profile.custom_theme_id.clone();
    theme.ambient_backdrop = match profile.ambient_mode {
        AmbientMode::Off => AmbientBackdropModePreference::Off,
        AmbientMode::Static => AmbientBackdropModePreference::Static,
        AmbientMode::Calm => AmbientBackdropModePreference::Calm,
    };
    prefs.set_theme(theme);
    let mut dock = prefs.dock().clone();
    dock.pinned_toolbar_actions = profile.pinned_actions.clone();
    prefs.set_dock(dock);
}

/// Maps a v2 `purloom_ui_core::Key` onto `ActionKey` for shortcut capture & rebinding.
pub fn action_key_from_v2_key(key: UiKey) -> Option<ActionKey> {
    match key {
        UiKey::Escape => Some(ActionKey::Escape),
        UiKey::Tab => Some(ActionKey::Tab),
        UiKey::Enter => Some(ActionKey::Enter),
        UiKey::Space => Some(ActionKey::Space),
        UiKey::Left => Some(ActionKey::Left),
        UiKey::Right => Some(ActionKey::Right),
        UiKey::Up => Some(ActionKey::Up),
        UiKey::Down => Some(ActionKey::Down),
        UiKey::Delete => Some(ActionKey::Delete),
        UiKey::F1 => Some(ActionKey::F1),
        UiKey::Char(ch) => match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' => {
                ActionKey::parse_token(ch.to_ascii_uppercase().encode_utf8(&mut [0; 4]))
            }
            // Ctrl+A..Ctrl+Z may arrive as ASCII 0x01..=0x1A from platform key events
            '\u{01}'..='\u{1a}' => {
                let letter = (b'A' + (ch as u8 - 1)) as char;
                ActionKey::parse_token(letter.encode_utf8(&mut [0; 4]))
            }
            ',' => Some(ActionKey::Comma),
            '.' => Some(ActionKey::Period),
            '/' => Some(ActionKey::Slash),
            '+' | '=' => Some(ActionKey::Plus),
            '-' => Some(ActionKey::Minus),
            '[' => Some(ActionKey::BracketLeft),
            ']' => Some(ActionKey::BracketRight),
            '`' => Some(ActionKey::Backquote),
            _ => None,
        },
    }
}

fn scope_display_label(scope: ActionScope) -> &'static str {
    match scope {
        ActionScope::Global => "Global",
        ActionScope::Arrangement => "Arrangement",
        ActionScope::Launcher => "Launcher",
        ActionScope::Mixer => "Mixer",
        ActionScope::PianoRoll => "Piano Roll",
        ActionScope::Graph => "Graph",
        ActionScope::Automation => "Automation",
        ActionScope::Audio => "Audio",
        ActionScope::Modal => "Modal",
    }
}

pub fn collect_shortcut_rows(registry: &ActionRegistry, mac: bool) -> Vec<ShortcutRowData> {
    let conflicts = registry.detect_conflicts();
    registry
        .all()
        .map(|desc| {
            let customized = registry.has_explicit_override(&desc.id);
            let binding = registry
                .primary_shortcut_label(&desc.id, mac)
                .unwrap_or_default();
            let conflict = conflicts
                .iter()
                .find(|c| c.first == desc.id || c.second == desc.id)
                .map(|c| {
                    let other = if c.first == desc.id {
                        &c.second
                    } else {
                        &c.first
                    };
                    format!("Conflict: {}", other.as_str())
                });
            ShortcutRowData {
                action_id: desc.id.as_str().to_owned(),
                label: desc.label.to_string(),
                group: desc.group.to_string(),
                scope: scope_display_label(desc.scope),
                binding,
                customized,
                conflict,
            }
        })
        .collect()
}

pub fn available_output_device_names() -> Vec<String> {
    let mut names = vec!["System Default Output".to_owned()];
    if let DeviceListing::Devices(devices) = enumerate_output_devices() {
        for dev in devices {
            if !dev.description.trim().is_empty() && !names.contains(&dev.description) {
                names.push(dev.description);
            }
        }
    }
    names
}

pub fn available_audio_driver_names() -> Vec<String> {
    if cfg!(target_os = "windows") {
        vec!["WASAPI".to_owned(), "ASIO".to_owned(), "Null".to_owned()]
    } else if cfg!(target_os = "macos") {
        vec!["CoreAudio".to_owned(), "Null".to_owned()]
    } else {
        vec!["ALSA".to_owned(), "PipeWire".to_owned(), "Null".to_owned()]
    }
}

pub fn format_quarantine_reason(reason: &QuarantineReason) -> String {
    match reason {
        QuarantineReason::LoadFailed(msg) => format!("载入失败：{msg}"),
        QuarantineReason::ProbeCrashed { exit_code, detail } => match exit_code {
            Some(code) => format!("扫描中断（退出码 {code}）：{detail}"),
            None => format!("扫描中断：{detail}"),
        },
        QuarantineReason::ProbeTimedOut { timeout_ms } => {
            format!("扫描超时（{timeout_ms} 毫秒）")
        }
        QuarantineReason::InvalidProbeOutput(msg) => format!("无法识别扫描结果：{msg}"),
        QuarantineReason::NoDescriptorsFound => "未识别到插件".to_owned(),
    }
}

fn resolved_pack_image_path(pack_json_path: &Path, loaded: &LoadedThemePack) -> Option<PathBuf> {
    let Some(BackdropSpec::Image { path: rel, .. }) = loaded.pack.backdrop.as_ref() else {
        return None;
    };
    let pack_dir = pack_json_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    resolve_safe_pack_image_path(pack_dir, rel).ok()
}

fn is_craft_suffix(inner: &str) -> bool {
    const CRAFTS: [&str; 4] = ["Glaze", "Letterpress", "Frost", "Anodized"];
    if CRAFTS.iter().any(|c| inner.eq_ignore_ascii_case(c)) {
        return true;
    }
    if let Some((head, num)) = inner.split_once(" #") {
        return CRAFTS.iter().any(|c| head.eq_ignore_ascii_case(c))
            && !num.is_empty()
            && num.chars().all(|ch| ch.is_ascii_digit());
    }
    false
}

fn clean_custom_theme_base(raw: &str, fallback: &str) -> String {
    let mut s = raw.trim();
    loop {
        let before = s;
        if let Some(rest) = s
            .get(..7)
            .filter(|p| p.eq_ignore_ascii_case("custom "))
            .and_then(|_| s.get(7..))
        {
            s = rest.trim_start();
        }
        if let Some((head, num)) = s.rsplit_once(" #") {
            if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
                s = head.trim_end();
            }
        }
        if let Some((head, inner)) = s
            .strip_suffix(')')
            .and_then(|no_close| no_close.rsplit_once(" ("))
        {
            if is_craft_suffix(inner) {
                s = head.trim_end();
            }
        }
        if s == before {
            break;
        }
    }
    if s.is_empty() {
        fallback.to_owned()
    } else {
        s.to_owned()
    }
}

pub(super) struct InsertDestination<'a> {
    studio: &'a crate::studio::Studio,
    track: TrackId,
    track_name: &'a str,
    scope: [u64; 3],
}

impl<'a> InsertDestination<'a> {
    pub(super) fn resolve(
        studio: &'a crate::studio::Studio,
        runtime: &V2SettingsRuntime,
        track: TrackId,
        scope: Option<[u64; 3]>,
    ) -> Option<Self> {
        let scope = scope?;
        if track.0 == 0
            || !runtime.is_verified_for_insert()
            || !studio.can_start_insert()
            || studio.selected_insert(track).is_some()
        {
            return None;
        }
        let t = studio.project().track(track)?;
        Some(Self {
            studio,
            track,
            track_name: &t.name,
            scope,
        })
    }
    fn vm(
        &self,
        desc: &purloom_plugin_host::PluginDescriptor,
    ) -> Option<purloom_features::dialogs_settings::ScannedInsertVm> {
        let binary = self.studio.local_insert_hash(desc)?;
        Some(purloom_features::dialogs_settings::ScannedInsertVm {
            track: self.track.0,
            revision: self.studio.revision(),
            epoch: self.studio.plugin_topology_epoch(),
            fingerprint: desc.local_scan_token(binary, self.scope),
        })
    }
}

impl V2Controller {
    pub(super) fn scanned_insert_scope(&self) -> Option<[u64; 3]> {
        (self.can_edit_plugin_settings()
            && self.verified_scan_generation == self.studio.local_scan_generation())
        .then_some([
            self.studio.generation().0,
            self.verified_scan_generation,
            self.workbench.settings_state.plugin_picker_epoch,
        ])
    }

    fn insert_scanned_plugin(
        &mut self,
        request: purloom_features::dialogs_settings::ScannedInsertVm,
    ) -> Result<(), String> {
        const STALE: &str = "轨道、工程或插件扫描已变化，请重新选择。";
        let desc = {
            let dest = InsertDestination::resolve(
                &self.studio,
                &self.settings_runtime,
                TrackId(self.workbench.vm.selected_track_id),
                self.scanned_insert_scope(),
            )
            .ok_or(STALE)?;
            let mut matches = self
                .settings_runtime
                .last_scan_report
                .as_ref()
                .ok_or(STALE)?
                .verified
                .iter()
                .filter(|d| dest.vm(d) == Some(request));
            let chosen = matches.next().ok_or(STALE)?;
            if matches.next().is_some() {
                return Err("此插件在扫描列表中不唯一，请检查扫描目录。".into());
            }
            chosen.clone()
        };
        self.check_insert_destination()?;
        let slot = self
            .available_plugin_slot()
            .ok_or("没有可用的外部插件槽位。")?;
        self.studio
            .request_scanned_insert(TrackId(request.track), slot, &desc)
    }
}

impl V2Controller {
    pub(super) fn selected_insert_vm(
        &self,
    ) -> Option<purloom_features::dialogs_settings::SelectedInsertVm> {
        let track = TrackId(self.workbench.vm.selected_track_id);
        let target = self.studio.project().track(track)?;
        let card = self.studio.selected_insert(track)?;
        Some(purloom_features::dialogs_settings::SelectedInsertVm {
            track: track.0,
            slot_id: card.slot_id,
            track_name: target.name.clone(),
            plugin_name: card.plugin_name.to_owned(),
            conflict: card.conflict.map(|live| {
                let name = self
                    .studio
                    .project()
                    .track(live.live_track)
                    .map(|t| t.name.as_str())
                    .unwrap_or("未知轨道");
                purloom_features::dialogs_settings::InsertConflictVm {
                    live_track: live.live_track.0,
                    live_slot: live.live_slot,
                    epoch: self.studio.plugin_topology_epoch(),
                    revision: self.studio.revision(),
                    live_name: format!("{name} · {}", live.name),
                }
            }),
            saved: card.saved,
            connected: card.connected,
            can_snapshot: card.can_snapshot,
            busy: card.busy || self.plugin_scan.is_some(),
        })
    }

    fn apply_insert_state_action(
        &mut self,
        action: &V2Action,
        track: u64,
        slot_id: u64,
    ) -> Result<(), String> {
        let current = self
            .selected_insert_vm()
            .filter(|vm| vm.track == track && vm.slot_id == slot_id && !vm.busy && track != 0)
            .ok_or("轨道、插件或当前任务已变更，请重新选择。")?;
        match action {
            V2Action::SnapshotExternalInsert { .. }
                if current.connected && current.can_snapshot =>
            {
                self.studio.request_insert_snapshot(slot_id)
            }
            V2Action::ReleaseInsertConflict {
                live_track,
                live_slot,
                epoch,
                revision,
                ..
            } => {
                self.studio.release_insert_conflict(
                    TrackId(track),
                    slot_id,
                    TrackId(*live_track),
                    *live_slot,
                    *epoch,
                    *revision,
                )?;
                self.record_notice("临时插件已断开。请在插件页重新连接已保存的音色。");
                Ok(())
            }
            _ if current.conflict.is_some() => {
                Err("当前插件与原记录冲突，请先核对要保留的音色。".to_owned())
            }
            V2Action::RestoreSavedInsert { .. } if current.saved && !current.connected => {
                self.studio.restore_scanned_insert(TrackId(track), slot_id)
            }
            V2Action::ForgetSavedInsert { .. } if current.saved => {
                self.studio.forget_saved_insert(TrackId(track), slot_id)?;
                self.record_notice("已移除工程中的插件记录，可撤销。已连接的实例不受影响。");
                Ok(())
            }
            _ => Err("插件当前不可执行此操作，请先检查连接和状态。".to_owned()),
        }
    }

    fn change_output_preferences(
        &mut self,
        driver: Option<String>,
        device: Option<String>,
        rate: Option<u32>,
        frames: Option<u32>,
    ) {
        match self
            .settings_runtime
            .save_output_preferences(driver, device, rate, frames)
        {
            Ok(()) => {
                self.workbench.vm.settings.set_output_preferences(
                    &self.settings_runtime.profile.audio_driver,
                    &self.settings_runtime.profile.output_device,
                    self.settings_runtime.profile.sample_rate,
                    self.settings_runtime.profile.buffer_size,
                );
                self.record_notice("仅更新了音频偏好，未切换输出设备或更改导出采样率。");
            }
            Err(error) => self.record_error(format!("未能保存音频偏好：{error}")),
        }
    }

    pub(super) fn save_changed_preferences(
        &mut self,
        edit: impl FnOnce(&mut V2SettingsProfile, &V2SettingsProfile),
    ) {
        if let Err(error) = self.settings_runtime.persist_fields(edit) {
            self.record_error(format!("设置仅在当前窗口生效，未能保存：{error}"));
        }
    }

    pub(super) fn apply_settings_action(&mut self, action: &V2Action) {
        match action {
            V2Action::InsertScannedPlugin(request) => {
                if let Err(err) = self.insert_scanned_plugin(*request) {
                    self.record_error(err);
                }
            }
            // I. Audio Settings & Window Controls (5 variants)
            V2Action::SetAudioSampleRate(sr) => {
                self.change_output_preferences(None, None, Some(*sr), None)
            }
            V2Action::SetAudioBufferSize(buf) => {
                self.change_output_preferences(None, None, None, Some(*buf))
            }
            V2Action::MinimizeWindow => {
                self.minimized = true;
                self.minimize_requested = true;
            }
            V2Action::MaximizeWindow => {
                self.maximized = !self.maximized;
                self.maximize_toggled = Some(self.maximized);
            }
            V2Action::CloseWindow => {
                if !self.prepare_recording_for_project_io() {
                    return;
                }
                self.finish_active_gesture();
                if self.plugin_scan.is_some() {
                    self.invalidate_plugin_scan();
                }
                self.request_project_transition(Request::Close);
            }

            V2Action::OpenSettings(tab) => {
                self.workbench.open_preferences_tab(*tab);
            }
            V2Action::ToggleAutosave(enabled) => {
                self.settings_runtime.profile.autosave_enabled = *enabled;
                self.save_changed_preferences(|p, local| {
                    p.autosave_enabled = local.autosave_enabled
                });
            }
            V2Action::CycleAutosaveInterval => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                let _ = self.cycle_autosave_interval(&mut rt);
                self.settings_runtime = rt;
            }
            V2Action::ToggleAutoRecovery(enabled) => {
                self.settings_runtime.profile.auto_recovery_enabled = *enabled;
                self.save_changed_preferences(|p, local| {
                    p.auto_recovery_enabled = local.auto_recovery_enabled
                });
            }
            V2Action::ToggleWelcomeOnStartup(enabled) => {
                self.settings_runtime.profile.welcome_on_startup = *enabled;
                self.save_changed_preferences(|p, local| {
                    p.welcome_on_startup = local.welcome_on_startup
                });
            }
            V2Action::ToggleDefaultClipFades(enabled) => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                let _ = self.set_default_clip_fades(&mut rt, *enabled);
                self.settings_runtime = rt;
            }
            V2Action::CycleAudioDriver => {
                let drivers = available_audio_driver_names();
                if !drivers.is_empty() {
                    let idx = drivers
                        .iter()
                        .position(|d| d == &self.settings_runtime.profile.audio_driver)
                        .map_or(0, |i| (i + 1) % drivers.len());
                    self.change_output_preferences(Some(drivers[idx].clone()), None, None, None);
                }
            }
            V2Action::CycleOutputDevice => {
                let devs = available_output_device_names();
                if !devs.is_empty() {
                    let idx = devs
                        .iter()
                        .position(|d| d == &self.settings_runtime.profile.output_device)
                        .map_or(0, |i| (i + 1) % devs.len());
                    self.change_output_preferences(None, Some(devs[idx].clone()), None, None);
                }
            }
            V2Action::AdjustMetronomeVolumeDb(db) => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) =
                    self.set_metronome_preferences(&mut rt, Some(*db), None, None, None)
                {
                    self.record_error(error);
                }
                self.settings_runtime = rt;
            }
            V2Action::ToggleMetronomeMute => {
                let next = !self.settings_runtime.profile.metronome_muted;
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) =
                    self.set_metronome_preferences(&mut rt, None, Some(next), None, None)
                {
                    self.record_error(error);
                }
                self.settings_runtime = rt;
            }
            V2Action::CycleMetronomeRouting => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) = self.cycle_metronome_routing(&mut rt) {
                    self.record_error(error);
                }
                self.settings_runtime = rt;
            }
            V2Action::CycleCountInBars => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) = self.cycle_count_in_bars(&mut rt) {
                    self.record_error(error);
                }
                self.settings_runtime = rt;
            }
            V2Action::CycleDagWorkers => {
                let cur = self.studio.dag_workers();
                let next = if cur >= 8 { 1 } else { cur * 2 };
                match self.studio.try_set_dag_workers(next) {
                    Ok(workers) => {
                        self.settings_runtime.profile.dag_workers = workers;
                        self.save_changed_preferences(|p, local| p.dag_workers = local.dag_workers);
                    }
                    Err(reason) => self.record_error(reason),
                }
            }
            V2Action::CycleAmbientMode => {
                let next = match self.workbench.workspace.ambient_mode {
                    AmbientMode::Calm => AmbientMode::Static,
                    AmbientMode::Static => AmbientMode::Off,
                    AmbientMode::Off => AmbientMode::Calm,
                };
                self.settings_runtime.profile.ambient_mode = next;
                self.workbench
                    .workspace
                    .update(WorkspaceMsg::SetAmbientMode(next));
                self.save_changed_preferences(|p, local| p.ambient_mode = local.ambient_mode);
            }
            V2Action::ToggleReducedMotion => {
                let next = !self.workbench.workspace.reduced_motion;
                self.settings_runtime.profile.reduced_motion = next;
                self.workbench
                    .workspace
                    .update(WorkspaceMsg::SetReducedMotion(next));
                self.save_changed_preferences(|p, local| p.reduced_motion = local.reduced_motion);
            }
            V2Action::ToggleReduceTransparency => {
                let next = !self.workbench.workspace.reduce_transparency;
                self.settings_runtime.profile.reduce_transparency = next;
                self.workbench
                    .workspace
                    .update(WorkspaceMsg::SetReduceTransparency(next));
                self.save_changed_preferences(|p, local| {
                    p.reduce_transparency = local.reduce_transparency
                });
            }
            V2Action::RebindShortcut {
                action_id,
                key,
                mods,
            } => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) = self.rebind_shortcut_from_key(&mut rt, action_id, *key, *mods) {
                    self.record_error(format!("未更改快捷键：{error}"));
                }
                self.settings_runtime = rt;
            }
            V2Action::ResetShortcut(action_id) => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) = self.reset_shortcut_binding(&mut rt, action_id) {
                    self.record_error(format!("未更改快捷键：{error}"));
                }
                self.settings_runtime = rt;
            }
            V2Action::ResetAllShortcuts => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(error) = self.reset_all_shortcut_bindings(&mut rt) {
                    self.record_error(format!("未更改快捷键：{error}"));
                }
                self.settings_runtime = rt;
            }
            V2Action::AddPluginSearchPath => {
                if let Some(ticket) = self.begin_plugin_folder() {
                    let picked = self.dialogs.pick_plugin_folder();
                    self.finish_plugin_folder(ticket.resolve(Ok(picked)));
                }
            }
            V2Action::RemovePluginSearchPath { index, path } => {
                self.remove_plugin_folder(*index, path)
            }
            V2Action::ToggleDefaultClapPaths => {
                let profile = &self.settings_runtime.profile;
                self.commit_plugin_paths(
                    profile.clap_search_paths.clone(),
                    !profile.include_default_clap_paths,
                );
            }
            V2Action::RemoveClapSearchPath(idx) => {
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(err) = self.remove_clap_search_path(&mut rt, *idx) {
                    self.record_error(format!("未能保存插件目录：{err}"));
                }
                self.settings_runtime = rt;
            }
            V2Action::ReleaseInsertConflict { track, slot_id, .. }
            | V2Action::SnapshotExternalInsert { track, slot_id }
            | V2Action::RestoreSavedInsert { track, slot_id }
            | V2Action::ForgetSavedInsert { track, slot_id } => {
                if let Err(err) = self.apply_insert_state_action(action, *track, *slot_id) {
                    self.record_error(err);
                }
            }
            V2Action::RescanClapPlugins => self.start_plugin_scan(),
            V2Action::ReloadClapWorker(slot_id) => {
                let rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                let _ = self.reload_clap_plugin_worker(&rt, *slot_id);
                self.settings_runtime = rt;
            }
            V2Action::UnquarantineClapPlugin(path) => {
                if self.plugin_scan.is_some() {
                    self.record_notice("请等待扫描结束后再解除隔离。");
                    return;
                }
                let mut rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                if let Err(err) = self.unquarantine_clap_plugin(&mut rt, Path::new(path)) {
                    self.record_error(format!("解除隔离失败：{err}"));
                }
                self.settings_runtime = rt;
            }
            V2Action::BypassClapSlot(slot_id) => {
                let rt =
                    std::mem::replace(&mut self.settings_runtime, V2SettingsRuntime::in_memory());
                let _ = self.bypass_clap_plugin_slot(&rt, *slot_id);
                self.settings_runtime = rt;
            }
            V2Action::RecoverLastSession => {
                let target = (!self.workbench.vm.crash_recovery.project_path.is_empty())
                    .then(|| PathBuf::from(&self.workbench.vm.crash_recovery.project_path))
                    .or_else(|| self.studio.folder().map(PathBuf::from));
                if let Some(folder) = target {
                    let _ = self.recover_session_from_journal(&folder);
                }
            }
            V2Action::DiscardRecovery => {
                let target = (!self.workbench.vm.crash_recovery.project_path.is_empty())
                    .then(|| PathBuf::from(&self.workbench.vm.crash_recovery.project_path))
                    .or_else(|| self.studio.folder().map(PathBuf::from));
                if let Some(folder) = target {
                    let _ = self.discard_crash_recovery(&folder);
                }
            }
            V2Action::ApplyCuratedTheme(kind) => {
                let loaded = kind.load();
                let name = loaded.pack.name.clone();
                self.custom_backdrop_source_path = None;
                self.workbench
                    .workspace
                    .update(WorkspaceMsg::SetControlCraft(None));
                self.workbench.set_theme_pack(Some(loaded));
                self.settings_runtime.profile.theme = self.workbench.workspace.theme;
                self.settings_runtime.profile.control_craft = None;
                self.settings_runtime.profile.custom_theme_id = Some(kind.id().to_owned());
                self.settings_runtime.profile.custom_theme_path = None;
                self.save_changed_preferences(|p, local| {
                    p.copy_theme_from(local);
                    p.control_craft = local.control_craft;
                });
                self.record_notice(format!("Applied theme pack: {name}"));
            }
            V2Action::SetControlCraft(craft) => {
                self.settings_runtime.profile.control_craft = *craft;
                self.workbench
                    .workspace
                    .update(WorkspaceMsg::SetControlCraft(*craft));
                self.workbench.sync_settings_vm_from_workspace();
                self.save_changed_preferences(|p, local| p.control_craft = local.control_craft);
            }
            V2Action::SetBackdropPreset(preset) => {
                self.custom_backdrop_source_path = None;
                self.workbench.apply_backdrop_preset(*preset);
                if *preset == purloom_features::BackdropPresetKind::Auto
                    && self.workbench.workspace.custom_theme_pack.is_none()
                {
                    self.settings_runtime.profile.theme = self.workbench.workspace.theme;
                    self.settings_runtime.profile.custom_theme_id = None;
                    self.settings_runtime.profile.custom_theme_path = None;
                    self.save_changed_preferences(V2SettingsProfile::copy_theme_from);
                }
            }
            V2Action::SetCustomBackdropImage { path } => {
                let Some(img_path) = path.clone() else {
                    self.record_notice("Select a PNG or WebP image for the custom backdrop");
                    return;
                };
                match load_backdrop_image_file(&img_path, BackdropFit::Cover, 1.0, None, 0.0) {
                    Ok(img) => {
                        let file_name = img_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("backdrop.png")
                            .to_owned();
                        let ws = &self.workbench.workspace;
                        let active_pal = ws.active_palette();
                        let active_craft = ws.active_craft();
                        let mut pack = if let Some(existing) = ws.custom_theme_pack.clone() {
                            existing
                        } else {
                            ThemePack {
                                schema_version: THEME_PACK_SCHEMA_VERSION,
                                id: "custom_backdrop_image".to_owned(),
                                name: format!("{} · Custom Image", ws.active_theme_name()),
                                base_preset: Some(ws.theme),
                                palette: if ws.custom_palette.is_some() {
                                    PaletteOverrides::from_palette(&active_pal)
                                } else {
                                    PaletteOverrides::default()
                                },
                                control_craft: ws.craft_override,
                                craft_params: Some(active_craft.craft_params),
                                backdrop: None,
                                clip_material: Some(active_craft.clip_material),
                                sheet_material: Some(active_craft.sheet_material),
                            }
                        };
                        pack.backdrop = Some(BackdropSpec::Image {
                            path: file_name.clone(),
                            fit: BackdropFit::Cover,
                            opacity: 1.0,
                            blur_px: 0.0,
                            tint: None,
                            grain: 0.0,
                        });
                        let pal = pack.resolved_palette();
                        let craft = pack.to_theme_craft(&pal);
                        self.custom_backdrop_source_path = Some(img_path);
                        self.workbench.set_theme_pack(Some(LoadedThemePack {
                            pack,
                            palette: pal,
                            craft,
                            backdrop_image: Some(img),
                        }));
                        self.record_notice(format!("Applied custom backdrop image: {file_name}"));
                    }
                    Err(err) => {
                        self.record_error(format!(
                            "invalid backdrop image at {}: {err}",
                            img_path.display()
                        ));
                    }
                }
            }
            V2Action::ImportCustomTheme { path } => {
                let Some(p) = path.as_deref().filter(|p| !p.as_os_str().is_empty()) else {
                    if let Some(dir) = self.settings_runtime.themes_dir() {
                        self.record_notice(format!(
                            "Provide a JSON theme path (user themes folder: {})",
                            dir.display()
                        ));
                    } else {
                        self.record_notice("Provide a JSON theme path to import");
                    }
                    return;
                };
                match ThemeManifest::load_from_path(p) {
                    Ok(loaded) => {
                        let name = loaded.pack.name.clone();
                        let id = loaded.pack.id.clone();
                        self.custom_backdrop_source_path = resolved_pack_image_path(p, &loaded);
                        self.workbench.set_theme_pack(Some(loaded));
                        self.settings_runtime.profile.theme = self.workbench.workspace.theme;
                        self.settings_runtime.profile.custom_theme_id = Some(id);
                        self.settings_runtime.profile.custom_theme_path = Some(p.to_path_buf());
                        self.save_changed_preferences(V2SettingsProfile::copy_theme_from);
                        self.record_notice(format!("Imported custom theme: {name}"));
                    }
                    Err(err) => {
                        self.record_error(format!("invalid theme JSON at {}: {err}", p.display()));
                    }
                }
            }
            V2Action::CreateThemeFromCurrent => {
                let _ = self.create_theme_from_current();
            }
            V2Action::SaveInspectorLayout => {
                let ws = &self.workbench.workspace;
                let rt = &mut self.settings_runtime;
                if rt.profile.inspector_sections != ws.inspector_sections
                    || rt.profile.inspector_collapsed != ws.inspector_collapsed
                {
                    if let Err(err) = rt.edit_local_profile(|p| {
                        p.inspector_sections = ws.inspector_sections;
                        p.inspector_collapsed = ws.inspector_collapsed;
                    }) {
                        self.record_error(format!("无法保存检查器布局：{err}"));
                        return;
                    }
                    rt.profile.inspector_sections = ws.inspector_sections;
                    rt.profile.inspector_collapsed = ws.inspector_collapsed;
                }
            }
            V2Action::TogglePinnedAction(action_id) => {
                use purloom_features::{actions_menu, topbar};
                let ws = &self.workbench.workspace;
                if !ws.pinned_actions.contains(action_id) {
                    if !actions_menu::can_pin(action_id) {
                        self.workbench.show_notice("此操作没有可固定的位置", false);
                        return;
                    }
                    if ws.pinned_actions.len() >= 12 {
                        self.workbench
                            .show_notice("已固定 12 项，请先取消一项", false);
                        return;
                    }
                    if topbar::is_topbar_pin_domain(action_id)
                        && topbar::topbar_pinned_actions(ws).len() >= topbar::MAX_TOPBAR_PINNED
                    {
                        self.workbench
                            .show_notice("顶栏已固定 6 项，请先取消一项", false);
                        return;
                    }
                }
                self.workbench
                    .workspace
                    .update(WorkspaceMsg::TogglePinnedAction(action_id.clone()));
                self.settings_runtime
                    .profile
                    .pinned_actions
                    .clone_from(&self.workbench.workspace.pinned_actions);
                self.save_changed_preferences(|p, local| {
                    p.pinned_actions.clone_from(&local.pinned_actions)
                });
            }

            _ => {}
        }
    }

    // -------------------------------------------------------------------------
    // A12: Crash Recovery Journal Check / Checkpoint / Restore / Discard
    // -------------------------------------------------------------------------

    pub fn probe_crash_recovery(&self, project_path: &Path) -> RecoveryProbe {
        Studio::probe_recovery(project_path)
    }

    pub fn probe_active_project_recovery(&self) -> Option<RecoveryProbe> {
        self.studio.folder().map(Studio::probe_recovery)
    }

    pub fn write_recovery_checkpoint_now(&mut self) -> Result<RecoverySnapshotInfo, String> {
        self.studio
            .write_recovery_checkpoint()
            .map_err(|e| e.to_string())
    }

    pub fn recover_session_from_journal(
        &mut self,
        project_path: &Path,
    ) -> Result<RecoverySnapshotInfo, String> {
        if self.studio.is_dirty()
            || self.auto_record.has_pending_target(|_| true)
            || self.active_gesture.is_some()
            || !matches!(
                self.studio.recording_activity(),
                crate::studio::RecordingActivity::Idle
            )
        {
            let message = "当前工程有未保存的编辑或录音，请先停止录音并另存工程，再恢复检查点";
            self.record_error(message.to_owned());
            return Err(message.to_owned());
        }
        let project_dir = resolve_project_dir(project_path);
        let offered = self.offered_recovery.clone().filter(|info| {
            project_dir_of_journal(&info.journal_path).as_deref() == Some(project_dir.as_path())
        });
        let result = if let Some(root) = self
            .owned_starter_dir
            .as_deref()
            .filter(|_| !crate::lifecycle::project_file(&project_dir).is_file())
        {
            self.studio
                .take_recovery_offer(&project_dir)
                .and_then(|slot| {
                    let starter = self
                        .studio
                        .folder()
                        .ok_or(crate::studio::RecoveryError::NoFolder)?;
                    let (project, folder, next) = slot.restore(root, starter, offered.as_ref())?;
                    Ok((
                        project,
                        folder,
                        crate::lifecycle::recovery::CheckpointTarget::Unsaved(next),
                    ))
                })
        } else {
            Studio::resume_project(&project_dir, offered.as_ref())
                .map(|(project, target)| (project, project_dir, target))
        };
        let (recovered, working_dir, resumed) = result.map_err(|e| {
            let msg = format!("恢复失败：{e}");
            self.record_error(msg.clone());
            msg
        })?;
        let statuses: BTreeMap<purloom_core::AssetId, AssetStatus> = recovered
            .project
            .assets()
            .iter()
            .map(|(&id, asset)| {
                let st = if working_dir.join(&asset.rel_path).is_file() {
                    AssetStatus::Ok
                } else {
                    AssetStatus::Missing
                };
                (id, st)
            })
            .collect();
        self.sync.reset_for_new_project();
        self.param_mod_overrides.clear();
        self.auto_record.clear();
        self.was_playing = false;
        self.studio
            .load_imported_project(recovered.project, statuses, working_dir, "");
        if matches!(
            resumed,
            crate::lifecycle::recovery::CheckpointTarget::Project(_)
        ) {
            self.replace_owned_dir(None);
        }
        self.studio.resume_checkpoint(resumed);
        self.studio.mark_unsaved();
        self.offered_recovery = None;
        self.record_notice(format!(
            "已恢复未保存的更改：{}（修订 {}）",
            recovered.info.project_identity, recovered.info.revision
        ));
        Ok(recovered.info)
    }

    pub fn discard_crash_recovery(&mut self, project_path: &Path) -> Result<(), String> {
        let project_dir = resolve_project_dir(project_path);
        let offered = self.offered_recovery.clone().filter(|info| {
            project_dir_of_journal(&info.journal_path).as_deref() == Some(project_dir.as_path())
        });
        let unsaved = !crate::lifecycle::project_file(&project_dir).is_file()
            && self.studio.unsaved_recovery_root().is_some();
        let clear_res = match offered {
            Some(info) if unsaved => self
                .studio
                .take_recovery_offer(&project_dir)
                .and_then(|slot| slot.discard_offer(&info).map_err(Into::into))
                .map_err(|e| e.to_string()),
            Some(info) => Studio::discard_recovery_point(&info).map_err(|e| e.to_string()),
            None if !unsaved
                && self.studio.folder() == Some(project_dir.as_path())
                && self.studio.has_session_checkpoint() =>
            {
                self.studio.clear_own_recovery().map_err(|e| e.to_string())
            }
            None => Err("请先打开对应工程，核对要丢弃的恢复版本".to_owned()),
        };
        clear_res.map_err(|e| {
            let msg = format!("丢弃失败：{e}");
            self.record_error(msg.clone());
            msg
        })?;
        if self.studio.folder() == Some(project_dir.as_path()) {
            self.studio.dismiss_project_checkpoint();
        }
        self.offered_recovery = None;
        self.record_notice("已丢弃崩溃恢复检查点");
        Ok(())
    }

    // -------------------------------------------------------------------------
    // A12: Preferences Updates (Audio, Theme, General, Auto-Save)
    // -------------------------------------------------------------------------

    pub fn apply_settings_profile_to_runtime(&mut self, runtime: &V2SettingsRuntime) {
        let p = &runtime.profile;
        self.workbench.vm.settings.set_output_preferences(
            &p.audio_driver,
            &p.output_device,
            p.sample_rate,
            p.buffer_size,
        );

        self.studio.set_click_mix(p.click_mix());
        self.studio.set_dag_workers(p.dag_workers);
        self.custom_backdrop_source_path = None;
        self.workbench.set_theme(p.theme);
        if let Some(custom_path) = p.custom_theme_path.as_deref() {
            if let Ok(loaded) = ThemeManifest::load_from_path(custom_path) {
                self.custom_backdrop_source_path = resolved_pack_image_path(custom_path, &loaded);
                self.workbench.set_theme_pack(Some(loaded));
            }
        } else if let Some(custom_id) = p.custom_theme_id.as_deref() {
            if let Some(curated) = CuratedThemeKind::from_id(custom_id) {
                self.workbench.set_theme_pack(Some(curated.load()));
            }
        }
        self.workbench
            .workspace
            .update(WorkspaceMsg::SetControlCraft(p.control_craft));
        self.workbench
            .workspace
            .update(WorkspaceMsg::SetAmbientMode(p.ambient_mode));
        self.workbench
            .workspace
            .update(WorkspaceMsg::SetReducedMotion(p.reduced_motion));
        self.workbench
            .workspace
            .update(WorkspaceMsg::SetReduceTransparency(p.reduce_transparency));
        self.workbench
            .workspace
            .update(WorkspaceMsg::SetPinnedActions(p.pinned_actions.clone()));
        self.workbench.workspace.inspector_sections = p.inspector_sections;
        self.workbench.workspace.inspector_collapsed = p.inspector_collapsed;
        self.workbench.workspace.inspector_scroll = [0.0; 2];
        self.workbench.sync_settings_vm_from_workspace();
    }

    pub fn create_theme_from_current(&mut self) -> Result<PathBuf, String> {
        let Some(themes_dir) = self.settings_runtime.themes_dir() else {
            let msg = "No user themes configuration directory available".to_owned();
            self.record_error(msg.clone());
            return Err(msg);
        };
        fs::create_dir_all(&themes_dir)
            .map_err(|e| format!("cannot create {}: {e}", themes_dir.display()))?;

        let ws = &self.workbench.workspace;
        let pal = ws.active_palette();
        let craft = ws.active_craft();
        let clean_base = clean_custom_theme_base(ws.active_theme_name(), ws.theme.name());
        let craft_label = match craft.control_craft {
            ControlCraft::Glaze => "Glaze",
            ControlCraft::Letterpress => "Letterpress",
            ControlCraft::Frost => "Frost",
            ControlCraft::Anodized => "Anodized",
        };
        let slug_raw: String = clean_base
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        let mut slug_root: String = slug_raw
            .split('_')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("_");
        if slug_root.len() > 48 {
            slug_root.truncate(48);
            slug_root = slug_root.trim_end_matches('_').to_owned();
        }
        if slug_root.is_empty() {
            slug_root = "custom".to_owned();
        }
        let craft_slug = craft_label.to_ascii_lowercase();
        let mut suffix = 1_u32;
        let (pack_id, json_path) = loop {
            let candidate_id = if suffix == 1 {
                format!("custom_{slug_root}_{craft_slug}")
            } else {
                format!("custom_{slug_root}_{craft_slug}_{suffix}")
            };
            let candidate_path = themes_dir.join(format!("{candidate_id}.json"));
            if !candidate_path.exists() {
                break (candidate_id, candidate_path);
            }
            suffix += 1;
        };
        let display_name = if suffix == 1 {
            format!("Custom {clean_base} ({craft_label})")
        } else {
            format!("Custom {clean_base} ({craft_label} #{suffix})")
        };

        let mut backdrop = ws
            .custom_theme_pack
            .as_ref()
            .and_then(|p| p.backdrop.clone())
            .or_else(|| {
                let shader = match ws.theme {
                    ThemeId::Day => BackdropShaderKind::DayPaper,
                    ThemeId::Night => BackdropShaderKind::NightMoonlit,
                    ThemeId::Meadow => BackdropShaderKind::MeadowFiber,
                    ThemeId::Tide => BackdropShaderKind::TideOcean,
                };
                Some(BackdropSpec::Shader {
                    shader,
                    params: BackdropShaderParams {
                        primary: craft.backdrop_primary,
                        secondary: craft.backdrop_secondary,
                        grain: craft.grain,
                        ..BackdropShaderParams::default()
                    },
                })
            });

        if let Some(BackdropSpec::Image {
            path: rel_existing,
            fit,
            opacity,
            blur_px,
            tint,
            grain,
        }) = backdrop.clone()
        {
            let resolved_src = self
                .custom_backdrop_source_path
                .clone()
                .filter(|p| p.is_file())
                .or_else(|| {
                    let pack_json = self.settings_runtime.profile.custom_theme_path.as_deref()?;
                    let pack_dir = pack_json
                        .parent()
                        .filter(|d| !d.as_os_str().is_empty())
                        .unwrap_or_else(|| Path::new("."));
                    resolve_safe_pack_image_path(pack_dir, &rel_existing).ok()
                });
            if let Some(src_img) = resolved_src {
                let assets_dir = themes_dir.join("assets");
                fs::create_dir_all(&assets_dir)
                    .map_err(|e| format!("cannot create {}: {e}", assets_dir.display()))?;
                let ext = src_img
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| !e.is_empty())
                    .unwrap_or("png");
                let rel = format!("assets/{pack_id}_backdrop.{ext}");
                let dst = themes_dir.join(&rel);
                let same_dest = dst.exists()
                    && fs::canonicalize(&src_img).ok() == fs::canonicalize(&dst).ok()
                    && fs::canonicalize(&dst).is_ok();
                if !same_dest {
                    fs::copy(&src_img, &dst)
                        .map_err(|e| format!("cannot copy backdrop image: {e}"))?;
                }
                backdrop = Some(BackdropSpec::Image {
                    path: rel,
                    fit,
                    opacity,
                    blur_px,
                    tint,
                    grain,
                });
            } else {
                backdrop = Some(BackdropSpec::Solid);
            }
        }

        let pack = ThemePack {
            schema_version: THEME_PACK_SCHEMA_VERSION,
            id: pack_id.clone(),
            name: display_name,
            base_preset: Some(ws.theme),
            palette: PaletteOverrides::from_palette(&pal),
            control_craft: Some(craft.control_craft),
            craft_params: Some(craft.craft_params),
            backdrop,
            clip_material: Some(craft.clip_material),
            sheet_material: Some(craft.sheet_material),
        };
        let bytes = serde_json::to_vec_pretty(&pack)
            .map_err(|e| format!("failed to serialize theme pack: {e}"))?;
        atomic_write_bytes(&json_path, &bytes)
            .map_err(|e| format!("cannot write {}: {e}", json_path.display()))?;

        let loaded = ThemeManifest::load_from_path(&json_path).map_err(|e| {
            let msg = format!("created theme failed validation: {e}");
            self.record_error(msg.clone());
            msg
        })?;
        let final_name = loaded.pack.name.clone();
        self.custom_backdrop_source_path = resolved_pack_image_path(&json_path, &loaded);
        self.workbench.set_theme_pack(Some(loaded));
        self.settings_runtime.profile.theme = self.workbench.workspace.theme;
        self.settings_runtime.profile.custom_theme_id = Some(pack_id);
        self.settings_runtime.profile.custom_theme_path = Some(json_path.clone());
        self.save_changed_preferences(V2SettingsProfile::copy_theme_from);
        self.record_notice(format!(
            "Created & activated theme '{final_name}' at {}",
            json_path.display()
        ));
        Ok(json_path)
    }

    pub fn set_audio_preferences(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        driver: Option<String>,
        output_device: Option<String>,
        sample_rate: Option<u32>,
        buffer_size: Option<u32>,
    ) -> Result<(), String> {
        runtime.save_output_preferences(driver, output_device, sample_rate, buffer_size)?;
        let p = &runtime.profile;
        self.workbench.vm.settings.set_output_preferences(
            &p.audio_driver,
            &p.output_device,
            p.sample_rate,
            p.buffer_size,
        );
        Ok(())
    }

    pub fn set_metronome_preferences(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        volume_db: Option<f32>,
        muted: Option<bool>,
        routing: Option<String>,
        count_in_bars: Option<u8>,
    ) -> Result<(), String> {
        if let Some(db) = volume_db.filter(|v| v.is_finite()) {
            runtime.profile.metronome_volume_db = db.clamp(-48.0, 0.0);
        }
        if let Some(m) = muted {
            runtime.profile.metronome_muted = m;
        }
        if let Some(r) = &routing {
            if METRONOME_ROUTINGS.contains(&r.trim()) {
                runtime.profile.metronome_routing = r.trim().to_owned();
            }
        }
        if let Some(bars) = count_in_bars {
            runtime.profile.count_in_bars = bars.min(8);
        }
        self.studio.set_click_mix(runtime.profile.click_mix());
        runtime.persist_fields(|disk, local| {
            if volume_db.is_some_and(f32::is_finite) {
                disk.metronome_volume_db = local.metronome_volume_db;
            }
            if muted.is_some() {
                disk.metronome_muted = local.metronome_muted;
            }
            if routing
                .as_deref()
                .is_some_and(|r| METRONOME_ROUTINGS.contains(&r.trim()))
            {
                disk.metronome_routing.clone_from(&local.metronome_routing);
            }
            if count_in_bars.is_some() {
                disk.count_in_bars = local.count_in_bars;
            }
        })
    }

    pub fn cycle_autosave_interval(
        &mut self,
        runtime: &mut V2SettingsRuntime,
    ) -> Result<u32, String> {
        let cur = runtime.profile.autosave_interval_secs;
        let idx = AUTOSAVE_INTERVALS_SECS
            .iter()
            .position(|&v| v == cur)
            .map_or(0, |i| (i + 1) % AUTOSAVE_INTERVALS_SECS.len());
        let next = AUTOSAVE_INTERVALS_SECS[idx];
        runtime.profile.autosave_interval_secs = next;
        runtime.persist_fields(|disk, local| {
            disk.autosave_interval_secs = local.autosave_interval_secs
        })?;
        self.record_notice(format!("自动保存间隔：{next} 秒"));
        Ok(next)
    }

    pub fn cycle_count_in_bars(&mut self, runtime: &mut V2SettingsRuntime) -> Result<u8, String> {
        let cur = runtime.profile.count_in_bars;
        let idx = COUNT_IN_OPTIONS
            .iter()
            .position(|&v| v == cur)
            .map_or(0, |i| (i + 1) % COUNT_IN_OPTIONS.len());
        let next = COUNT_IN_OPTIONS[idx];
        runtime.edit_local_profile(|p| p.count_in_bars = next)?;
        runtime.profile.count_in_bars = next;
        Ok(next)
    }

    pub fn cycle_metronome_routing(
        &mut self,
        runtime: &mut V2SettingsRuntime,
    ) -> Result<String, String> {
        let idx = METRONOME_ROUTINGS
            .iter()
            .position(|&r| r == runtime.profile.metronome_routing)
            .map_or(0, |i| (i + 1) % METRONOME_ROUTINGS.len());
        let next = METRONOME_ROUTINGS[idx].to_owned();
        self.set_metronome_preferences(runtime, None, None, Some(next.clone()), None)?;
        Ok(next)
    }

    pub fn set_theme_preference(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        theme: ThemeId,
    ) -> Result<(), String> {
        runtime.profile.theme = theme;
        runtime.profile.custom_theme_id = None;
        runtime.profile.custom_theme_path = None;
        self.custom_backdrop_source_path = None;
        self.workbench.set_theme(theme);
        runtime.persist_fields(V2SettingsProfile::copy_theme_from)
    }

    pub fn set_control_craft_preference(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        craft: Option<ControlCraft>,
    ) -> Result<(), String> {
        runtime.profile.control_craft = craft;
        self.workbench
            .workspace
            .update(WorkspaceMsg::SetControlCraft(craft));
        runtime.persist_fields(|p, local| p.control_craft = local.control_craft)
    }

    pub fn set_default_clip_fades(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        enabled: bool,
    ) -> Result<(), String> {
        runtime.profile.default_clip_fades = enabled;
        if self.studio.is_open() {
            let fades = if enabled {
                EdgeFades {
                    length_us: (runtime.profile.default_fade_ms * 1_000.0).round() as u32,
                    mode: EdgeFadeMode::OnDemand,
                }
            } else {
                EdgeFades {
                    length_us: 0,
                    mode: EdgeFadeMode::OnDemand,
                }
            };
            let applied = self.studio.commit(CoreCommand::SetEdgeFades(fades));
            self.record_applied_message(applied.message);
        }
        runtime.persist_fields(|p, local| p.default_clip_fades = local.default_clip_fades)
    }

    // -------------------------------------------------------------------------
    // A12: Keymap / Shortcut Rebind & Reset
    // -------------------------------------------------------------------------

    pub fn rebind_shortcut_from_key(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        action_id: &str,
        key: UiKey,
        mods: Modifiers,
    ) -> Result<String, String> {
        let mac = cfg!(target_os = "macos");
        if (mac && mods.ctrl) || (!mac && mods.meta) {
            return Err("当前平台不支持将这个修饰键存为快捷键。".into());
        }
        let action_key =
            action_key_from_v2_key(key).ok_or_else(|| "不支持将这个按键存为快捷键。".to_owned())?;
        let primary = if mac { mods.meta } else { mods.ctrl };
        let chord = ActionChord::exact(action_key, primary, mods.shift, mods.alt);
        let id = ActionId::owned(action_id);
        runtime.update_shortcuts(|registry| {
            registry
                .set_user_triggers(&id, vec![ActionTrigger::Key(chord)])
                .map_err(|e| e.to_string())
        })?;
        let label = chord.label(mac);
        self.record_notice(format!("快捷键已更新：{label}"));
        Ok(label)
    }

    pub fn reset_shortcut_binding(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        action_id: &str,
    ) -> Result<(), String> {
        let id = ActionId::owned(action_id);
        runtime.update_shortcuts(|registry| {
            registry
                .try_reset_user_triggers(&id)
                .map_err(|e| e.to_string())
        })?;
        self.record_notice("已恢复默认快捷键。");
        Ok(())
    }

    pub fn reset_all_shortcut_bindings(
        &mut self,
        runtime: &mut V2SettingsRuntime,
    ) -> Result<(), String> {
        runtime.update_shortcuts(|registry| {
            registry.reset_all_user_triggers();
            Ok(())
        })?;
        self.record_notice("已恢复全部默认快捷键。");
        Ok(())
    }

    // -------------------------------------------------------------------------
    // A13: CLAP Scan, Quarantine Management, Crash Banner & Worker Reload
    // -------------------------------------------------------------------------

    pub fn scan_clap_plugins(
        &mut self,
        runtime: &mut V2SettingsRuntime,
    ) -> Result<ScanReport, String> {
        let config = runtime.plugin_scan_config();
        let probe = OutOfProcessWorkerProbe::new(config.probe_timeout);
        self.scan_clap_plugins_with_probe(runtime, config, probe)
    }

    pub fn scan_clap_plugins_with_probe<P: PluginProbeBackend>(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        config: ScannerConfig,
        probe: P,
    ) -> Result<ScanReport, String> {
        self.invalidate_plugin_scan();
        let mut scanner = match PluginScanner::with_probe(config, probe) {
            Ok(s) => s,
            Err(err) => {
                let msg = err.to_string();
                runtime.last_scan_error = Some(msg.clone());
                self.record_error(format!("CLAP scan init failed: {msg}"));
                return Err(msg);
            }
        };
        if runtime.scan_cache_path.is_none() && !runtime.scan_cache.is_empty() {
            *scanner.cache_mut() = runtime.scan_cache.clone();
        }
        match scanner.scan() {
            Ok(report) => {
                runtime.scan_cache = scanner.cache().clone();
                if let Some(path) = runtime.scan_cache_path.as_deref() {
                    let _ = runtime.scan_cache.save_atomic(path);
                }
                runtime.last_scan_error = None;
                self.studio
                    .use_local_insert_scan(&runtime.scan_cache, &report);
                runtime.last_scan_report = Some(report.clone());
                self.record_notice(format!(
                    "CLAP scan complete: {} verified, {} quarantined",
                    report.verified.len(),
                    report.quarantined.len()
                ));
                Ok(report)
            }
            Err(err) => {
                let msg = err.to_string();
                runtime.last_scan_error = Some(msg.clone());
                self.record_error(format!("CLAP scan failed: {msg}"));
                Err(msg)
            }
        }
    }

    fn can_edit_plugin_settings(&self) -> bool {
        let state = &self.workbench.settings_state;
        state.open
            && state.tab == purloom_features::dialogs_settings::SettingsTab::Extensions
            && matches!(
                self.workbench.active_dialog,
                Some(purloom_features::shell::ShellDialogSlot::Preferences { .. })
            )
            && self.plugin_scan.is_none()
            && self.pending_project.is_none()
            && !self.studio.insert_job_pending()
            && !self.should_close
    }

    pub(super) fn begin_plugin_folder(&mut self) -> Option<PluginFolderTicket> {
        if !self.can_edit_plugin_settings() {
            return None;
        }
        self.workbench.settings_state.invalidate_plugin_picker();
        let profile = &self.settings_runtime.profile;
        Some(PluginFolderTicket {
            epoch: self.workbench.settings_state.plugin_picker_epoch,
            roots: profile.clap_search_paths.clone(),
            defaults: profile.include_default_clap_paths,
        })
    }

    pub(super) fn finish_plugin_folder(&mut self, reply: PluginFolderReply) {
        let PluginFolderReply { ticket, choice } = reply;
        if self.workbench.settings_state.plugin_picker_epoch != ticket.epoch {
            return;
        }
        self.workbench.settings_state.invalidate_plugin_picker();
        let profile = &self.settings_runtime.profile;
        if !self.can_edit_plugin_settings()
            || profile.clap_search_paths != ticket.roots
            || profile.include_default_clap_paths != ticket.defaults
        {
            return;
        }
        match choice {
            Err(message) => self.record_error(message),
            Ok(None) => {}
            Ok(Some(PluginFolderChoice::Existing(index))) => {
                self.workbench.settings_state.select_plugin_folder(index);
                self.record_notice("此目录已在列表中。");
            }
            Ok(Some(PluginFolderChoice::New(path))) => {
                let mut roots = ticket.roots;
                let added = roots.len();
                roots.push(path);
                if self.commit_plugin_paths(roots, ticket.defaults) {
                    self.workbench.settings_state.select_plugin_folder(added);
                    self.record_notice("已添加目录。点「重新扫描」查找插件。");
                }
            }
        }
    }

    fn finish_plugin_paths(&mut self, outcome: PluginRootsWrite) -> Result<(), String> {
        self.invalidate_plugin_scan();
        match outcome {
            PluginRootsWrite::Saved => Ok(()),
            PluginRootsWrite::Refreshed => {
                Err("其他窗口已更改目录，已刷新列表，请重新选择。".into())
            }
        }
    }

    fn commit_plugin_paths(&mut self, paths: Vec<PathBuf>, defaults: bool) -> bool {
        let result = self
            .settings_runtime
            .persist_plugin_roots(paths, defaults)
            .and_then(|outcome| self.finish_plugin_paths(outcome));
        if let Err(err) = result {
            self.record_error(format!("未能保存插件目录：{err}"));
            return false;
        }
        true
    }

    fn remove_plugin_folder(&mut self, index: usize, path: &str) {
        if !self.can_edit_plugin_settings() {
            return;
        }
        let profile = &self.settings_runtime.profile;
        if profile
            .clap_search_paths
            .get(index)
            .and_then(|p| p.to_str())
            != Some(path)
        {
            self.record_error("目录列表已变化，请重新选择。");
            return;
        }
        let mut roots = profile.clap_search_paths.clone();
        roots.remove(index);
        let selected = index.min(roots.len().saturating_sub(1));
        if self.commit_plugin_paths(roots, profile.include_default_clap_paths) {
            self.workbench.settings_state.select_plugin_folder(selected);
            self.record_notice("已从扫描范围移除目录，磁盘文件未改动。");
        }
    }

    pub fn add_clap_search_path(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        path: PathBuf,
    ) -> Result<(), String> {
        if let PluginFolderChoice::New(path) =
            validate_plugin_folder(&runtime.profile.clap_search_paths, path)?
        {
            let mut paths = runtime.profile.clap_search_paths.clone();
            paths.push(path);
            let outcome =
                runtime.persist_plugin_roots(paths, runtime.profile.include_default_clap_paths)?;
            self.finish_plugin_paths(outcome)?;
        }
        Ok(())
    }

    pub fn remove_clap_search_path(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        index: usize,
    ) -> Result<(), String> {
        if index < runtime.profile.clap_search_paths.len() {
            let mut paths = runtime.profile.clap_search_paths.clone();
            paths.remove(index);
            let outcome =
                runtime.persist_plugin_roots(paths, runtime.profile.include_default_clap_paths)?;
            self.finish_plugin_paths(outcome)?;
        }
        Ok(())
    }

    pub fn unquarantine_clap_plugin(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        plugin_path: &Path,
    ) -> Result<bool, String> {
        if self.plugin_scan.is_some() {
            self.invalidate_plugin_scan();
        }
        let mut cache = runtime.scan_cache.clone();
        let removed = cache.unquarantine(plugin_path);
        if removed {
            if let Some(cache_path) = runtime.scan_cache_path.as_deref() {
                let current =
                    PluginScanCache::load_or_default(cache_path).map_err(|e| e.to_string())?;
                if current != runtime.scan_cache {
                    self.invalidate_plugin_scan();
                    runtime.last_scan_report = None;
                    return Err("插件列表已变更，请重新扫描后再解除隔离。".into());
                }
                cache.save_atomic(cache_path).map_err(|e| e.to_string())?;
            }
            runtime.scan_cache = cache;
            runtime.last_scan_report = None;
            runtime.last_scan_error = None;
            self.record_notice("已解除隔离，请点「重新扫描」再次验证插件。");
        }
        Ok(removed)
    }

    pub fn insert_clap_plugin_slot(
        &mut self,
        runtime: &mut V2SettingsRuntime,
        slot_id: u64,
        track_id: TrackId,
        descriptor: PluginDescriptor,
        device_id: Option<u64>,
    ) -> Result<WorkerFence, String> {
        self.check_insert_destination()?;
        let plugin_name = descriptor.name.clone();
        let stable_id = descriptor.stable_id.clone();
        let fence = self
            .studio
            .insert_external_plugin(slot_id, track_id, descriptor)
            .map_err(|e| {
                let msg = e.to_string();
                self.record_error(format!("Failed to load CLAP plugin '{plugin_name}': {msg}"));
                msg
            })?;
        runtime.hosted_slots.insert(
            slot_id,
            HostedClapSlotMeta {
                slot_id,
                device_id,
                track_id,
                plugin_name: plugin_name.clone(),
                stable_id,
            },
        );
        self.record_temporary_insert(&plugin_name);
        Ok(fence)
    }

    pub fn poll_hosted_clap_slots(&self, runtime: &V2SettingsRuntime) -> Vec<HostedClapSlotReport> {
        self.poll_hosted_insert_slots(runtime)
            .into_iter()
            .filter(|slot| !slot.is_vst3)
            .collect()
    }

    pub(super) fn poll_hosted_insert_slots(
        &self,
        runtime: &V2SettingsRuntime,
    ) -> Vec<HostedClapSlotReport> {
        self.studio
            .hosted_insert_slots()
            .map(|(slot_id, track_id, desc, monitor)| {
                let is_vst3 = desc.format == purloom_engine::PluginFormat::Vst3;
                let status = monitor.status();
                let auto_bypassed = monitor.is_auto_bypassed();
                let reconnect_from_saved = is_vst3
                    && (status != PluginStatus::Ready || auto_bypassed)
                    && self.studio.selected_insert(track_id).is_some_and(|card| {
                        card.saved && card.slot_id == slot_id && card.conflict.is_none()
                    });
                // Optional legacy project links can outlive a removed or reused slot.
                let device_id = runtime
                    .hosted_slots
                    .get(&slot_id)
                    .filter(|meta| meta.track_id == track_id && meta.stable_id == desc.stable_id)
                    .and_then(|meta| meta.device_id);
                HostedClapSlotReport {
                    slot_id,
                    device_id,
                    track_id,
                    plugin_name: desc.name.clone(),
                    stable_id: desc.stable_id.clone(),
                    vendor: desc.vendor.clone(),
                    version: desc.version.clone(),
                    path: desc.path.clone(),
                    is_vst3,
                    reconnect_from_saved,
                    status,
                    generation: monitor.generation().0,
                    auto_bypassed,
                    fault_count: monitor.fault_count(),
                }
            })
            .collect()
    }

    pub fn reload_clap_plugin_worker(
        &mut self,
        _runtime: &V2SettingsRuntime,
        slot_id: u64,
    ) -> Result<WorkerFence, String> {
        let name = self
            .studio
            .hosted_clap_slots()
            .find(|(id, ..)| *id == slot_id)
            .map(|(_, _, desc, _)| desc.name.clone());
        let Some(name) = name else {
            let msg = format!("找不到 CLAP 插件槽 {slot_id}，未重新加载。");
            self.record_error(&msg);
            return Err(msg);
        };
        self.finish_active_gesture();
        match self.studio.recover_external_plugin(slot_id) {
            Ok((fence, _outcomes)) => {
                self.record_notice(format!(
                    "已重新加载「{name}」（第 {} 代）",
                    fence.worker_generation.0
                ));
                Ok(fence)
            }
            Err(err) => {
                let msg = err.to_string();
                self.record_error(format!("重新加载「{name}」失败：{msg}"));
                Err(msg)
            }
        }
    }

    pub fn bypass_clap_plugin_slot(&mut self, _runtime: &V2SettingsRuntime, slot_id: u64) -> bool {
        // A project device is not the hosted processor. Toggling it would change a
        // different signal path while both playback and export kept the plugin active.
        let bypassed = self
            .studio
            .hosted_clap_slots()
            .find(|(id, ..)| *id == slot_id)
            .map(|(_, _, _, monitor)| monitor.is_auto_bypassed());
        match bypassed {
            None => self.record_error(format!("找不到 CLAP 插件槽 {slot_id}。")),
            Some(true) => self.record_notice("该插件已自动旁通。可在扩展设置中重新加载。"),
            Some(false) => self.record_error("暂不支持手动旁通外部 CLAP 插件，信号路径未更改。"),
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use purloom_core::{Command as CoreCommand, Project};
    use purloom_engine::{PluginDescriptor, PluginFormat, PluginId, WorkerPluginSpec};
    use purloom_plugin_host::{PluginProbeBackend, ProbeOutcome, ScanError};
    use purloom_ui_core::{AmbientMode, Key as UiKey, Modifiers, ThemeId};

    use super::*;
    use crate::studio::{RecoveryProbe, Services, Studio};
    use crate::v2_app::{V2Controller, V2HeadlessApp};

    struct TempSettingsDir(PathBuf);

    impl TempSettingsDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "purloom-settings-test-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempSettingsDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct StubProbe {
        fail_match: String,
    }

    impl PluginProbeBackend for StubProbe {
        fn probe_clap(&mut self, path: &Path) -> Result<ProbeOutcome, ScanError> {
            let fname = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            if fname.contains(&self.fail_match) {
                return Ok(ProbeOutcome::Failed(QuarantineReason::ProbeTimedOut {
                    timeout_ms: 3000,
                }));
            }
            Ok(ProbeOutcome::Verified(vec![PluginDescriptor {
                id: PluginId(1),
                stable_id: format!("test.{fname}"),
                name: fname,
                vendor: "TestVendor".to_owned(),
                version: "1.0.0".to_owned(),
                format: PluginFormat::Clap,
                path: path.to_path_buf(),
                audio_inputs: 2,
                audio_outputs: 2,
                supports_note_input: true,
                supports_param_mod: true,
                has_gui: false,
                default_latency_frames: 0,
            }]))
        }
    }

    #[test]
    fn count_in_cycles_through_eight_bars_without_touching_unrelated_preferences() {
        use purloom_features::V2Action;
        let dir = TempSettingsDir::new("count-in");
        let studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            dir.0.clone(),
            Services::headless(),
        );
        let mut ctrl = V2Controller::new(
            studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        let runtime = V2SettingsRuntime::in_directory(&dir.0);
        let prefs = runtime.prefs_path.clone().unwrap();
        ctrl.set_settings_runtime(runtime);
        let before = fs::read(&prefs).ok();
        for (i, bars) in [2, 4, 8, 0, 1].into_iter().enumerate() {
            ctrl.dispatch_actions(&[V2Action::CycleCountInBars]);
            ctrl.poll_and_sync(0.01 * (i + 1) as f64);
            assert_eq!(ctrl.vm().settings.count_in_bars, bars);
            assert_eq!(
                V2SettingsRuntime::in_directory(&dir.0)
                    .profile
                    .count_in_bars,
                bars
            );
            assert_eq!(fs::read(&prefs).ok(), before);
        }
        let mut blocked = V2SettingsRuntime::in_directory(&dir.0);
        let parent = dir.0.join("regular-file");
        fs::write(&parent, b"keep").unwrap();
        blocked.v2_settings_path = Some(parent.join("v2-settings.json"));
        ctrl.set_settings_runtime(blocked);
        ctrl.dispatch_actions(&[V2Action::CycleCountInBars]);
        ctrl.poll_and_sync(0.06);
        assert!(ctrl.last_error().is_some());
        assert_eq!(ctrl.vm().settings.count_in_bars, 1);
        assert_eq!(fs::read(parent).unwrap(), b"keep");
    }

    #[test]
    fn crash_recovery_journal_autosave_restore_and_discard_round_trip() {
        let dir = TempSettingsDir::new("recovery");
        let studio = Studio::from_project(
            Project::new(),
            BTreeMap::new(),
            dir.0.clone(),
            Services::headless(),
        );
        let mut ctrl = V2Controller::new(
            studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        let mut runtime = V2SettingsRuntime::in_directory(&dir.0);
        runtime.profile.autosave_interval_secs = 15;
        ctrl.set_settings_runtime(runtime);

        assert!(
            ctrl.studio_mut()
                .commit(CoreCommand::AddTrack {
                    name: "Recovered Pad".to_owned(),
                })
                .changed
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(
            ctrl.probe_crash_recovery(&dir.0),
            RecoveryProbe::Available(_)
        ) {
            assert!(
                Instant::now() < deadline,
                "the live loop never wrote a checkpoint"
            );
            ctrl.poll_and_sync(20.0);
            std::thread::sleep(Duration::from_millis(5));
        }

        // Simulate restart into a fresh controller and recover unsaved session
        drop(ctrl);
        let fresh_studio =
            Studio::create_starter(dir.0.join("fresh"), Services::headless()).unwrap();
        let mut fresh_ctrl = V2Controller::new(
            fresh_studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        let info = fresh_ctrl.recover_session_from_journal(&dir.0).unwrap();
        assert_eq!(info.revision, 1);
        assert!(fresh_ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .any(|t| t.name == "Recovered Pad"));

        fresh_ctrl.discard_crash_recovery(&dir.0).unwrap();
        assert_eq!(fresh_ctrl.probe_crash_recovery(&dir.0), RecoveryProbe::None);
    }

    #[test]
    fn dock_inspector_choices_survive_a_restart_without_changing_the_song() {
        use purloom_ui_core::{InputEvent, PointerButton, WidgetId};
        let dir = TempSettingsDir::new("inspector");
        let load = || {
            let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
            app.controller_mut()
                .set_settings_runtime(V2SettingsRuntime::in_directory(&dir.0));
            app.tick(1440, 900, 1.0, 0.016, &[], 0.);
            app
        };
        let click = |app: &mut V2HeadlessApp, id| {
            let pos = app.workbench().hit_stack().get(id).unwrap().rect.center();
            let events = [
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
            app.tick(1440, 900, 1.0, 0.016, &events, 0.12);
        };
        let mut app = load();
        click(&mut app, WidgetId::named("inspector.routing"));
        click(&mut app, WidgetId::named("inspector.collapse"));
        assert!(!app.studio().is_dirty());
        assert!(app.workbench().workspace.inspector_collapsed);
        drop(app);
        let mut reopened = load();
        assert!(reopened.workbench().workspace.inspector_collapsed);
        click(&mut reopened, WidgetId::named("inspector.collapse"));
        assert!(!reopened.workbench().workspace.inspector_sections[0]);
        assert!(reopened
            .workbench()
            .hit_stack()
            .get(purloom_features::inspector::ID_INSP_IO_OUT)
            .is_none());
        click(&mut reopened, WidgetId::named("inspector.reset"));
        assert!(!reopened.studio().is_dirty());
        drop(reopened);
        let reset = load();
        assert!(reset
            .workbench()
            .hit_stack()
            .get(purloom_features::inspector::ID_INSP_IO_OUT)
            .is_some());
    }

    #[test]
    fn dock_short_arrangement_starts_framed_and_keeps_manual_zoom() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let end = app
            .vm()
            .clips
            .iter()
            .map(|c| c.start_tick + c.length_ticks)
            .fold(0.0, f64::max);
        let bars = end / app.vm().bar_ticks();
        assert!(bars > 0. && bars <= 16.);
        assert_eq!(app.vm().visible_bars, (bars.ceil() as u32).max(8));
        app.workbench_mut().vm.visible_bars = 20;
        app.dispatch_actions(&[V2Action::SetBpm {
            bpm: 127.,
            phase: purloom_features::ControlPhase::End,
        }]);
        app.poll_and_sync(0.1);
        assert_eq!(app.vm().visible_bars, 20);
    }

    #[test]
    fn n3y_audio_preferences_persist_without_fabricating_a_device_or_a_buffer() {
        let dir = TempSettingsDir::new("offline-audio");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        app.controller_mut()
            .set_settings_runtime(V2SettingsRuntime::in_directory(&dir.0));
        app.poll_and_sync(0.0);
        app.dispatch_actions(&[
            V2Action::SetAudioSampleRate(96_000),
            V2Action::SetAudioBufferSize(512),
        ]);
        app.poll_and_sync(0.1);
        assert_eq!(app.vm().buffer_frames, None);
        let saved = V2SettingsRuntime::in_directory(&dir.0);
        assert_eq!(saved.profile.sample_rate, 96_000);
        assert_eq!(saved.profile.buffer_size, 512);
    }

    #[test]
    fn n3y_unwritable_audio_preferences_do_not_commit_or_claim_changes() {
        let dir = TempSettingsDir::new("blocked-audio-preferences");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut rt = V2SettingsRuntime::in_directory(&dir.0);
        rt.v2_settings_path = Some(dir.0.clone());
        let before = rt.profile.clone();
        assert!(app
            .controller_mut()
            .set_audio_preferences(
                &mut rt,
                Some("Other".into()),
                Some("Other DAC".into()),
                Some(96_000),
                Some(512)
            )
            .is_err());
        assert_eq!(rt.profile, before);
    }

    #[test]
    fn n3x_other_windows_cannot_undo_the_latest_audio_preferences_or_layout() {
        for writer in ["theme", "count", "inspector"] {
            let dir = TempSettingsDir::new(writer);
            let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
            let mut a = V2SettingsRuntime::in_directory(&dir.0);
            let mut stale = V2SettingsRuntime::in_directory(&dir.0);
            a.save_output_preferences(
                Some("test-host".into()),
                Some("test-dac".into()),
                Some(96_000),
                Some(512),
            )
            .unwrap();
            let ctrl = app.controller_mut();
            match writer {
                "theme" => ctrl
                    .set_theme_preference(&mut stale, ThemeId::Tide)
                    .unwrap(),
                "count" => assert_eq!(ctrl.cycle_count_in_bars(&mut stale).unwrap(), 2),
                _ => {
                    ctrl.set_settings_runtime(stale);
                    ctrl.workbench.workspace.inspector_collapsed = true;
                    ctrl.dispatch_actions(&[V2Action::SaveInspectorLayout]);
                }
            }
            ctrl.set_metronome_preferences(&mut a, None, Some(true), None, None)
                .unwrap();
            let p = V2SettingsRuntime::in_directory(&dir.0).profile;
            assert!(p.metronome_muted);
            assert_eq!((p.sample_rate, p.buffer_size), (96_000, 512), "{writer}");
            assert_eq!(
                (p.audio_driver.as_str(), p.output_device.as_str()),
                ("test-host", "test-dac")
            );
            match writer {
                "theme" => assert_eq!(p.theme, ThemeId::Tide),
                "count" => assert_eq!(p.count_in_bars, 2),
                _ => assert!(p.inspector_collapsed),
            }
        }
    }

    #[test]
    fn n3x_stale_profile_does_not_replace_an_unreadable_file() {
        let dir = TempSettingsDir::new("bad-v2");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut rt = V2SettingsRuntime::in_directory(&dir.0);
        let path = rt.v2_settings_path.clone().unwrap();
        fs::write(&path, b"{broken").unwrap();
        assert!(app.controller_mut().cycle_count_in_bars(&mut rt).is_err());
        assert_eq!(rt.profile.count_in_bars, 1);
        assert!(rt.persist_profile().is_err());
        assert_eq!(fs::read(path).unwrap(), b"{broken");
    }

    fn shortcut_mods() -> Modifiers {
        Modifiers {
            ctrl: !cfg!(target_os = "macos"),
            meta: cfg!(target_os = "macos"),
            shift: true,
            ..Modifiers::default()
        }
    }

    #[test]
    fn n3x_a_competing_writer_never_changes_live_keys_or_overwrites_settings() {
        let dir = TempSettingsDir::new("locked");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let mut rt = V2SettingsRuntime::in_directory(&dir.0);
        let target = rt.v2_settings_path.clone().unwrap();
        rt.persist_profile().unwrap();
        let before = fs::read(&target).unwrap();
        let lease = crate::lifecycle::recovery::acquire_settings_lease(&dir.0).unwrap();
        let id = ActionId::builtin("open_preferences");
        assert!(ctrl
            .rebind_shortcut_from_key(&mut rt, id.as_str(), UiKey::Char('p'), shortcut_mods())
            .is_err());
        assert!(!rt.registry.has_explicit_override(&id));
        assert!(rt
            .save_output_preferences(None, None, Some(96_000), None)
            .is_err());
        assert!(ctrl.cycle_count_in_bars(&mut rt).is_err());
        assert!(rt.persist_profile().is_err());
        assert_eq!(fs::read(&target).unwrap(), before);
        assert_eq!(rt.profile.sample_rate, 48_000);
        assert_eq!(rt.profile.count_in_bars, 1);
        drop(lease);
        ctrl.rebind_shortcut_from_key(&mut rt, id.as_str(), UiKey::Char('p'), shortcut_mods())
            .unwrap();
        rt.save_output_preferences(None, None, Some(96_000), None)
            .unwrap();
        assert_eq!(
            V2SettingsRuntime::in_directory(&dir.0).profile.sample_rate,
            96_000
        );
    }

    #[test]
    fn n3x_two_windows_keep_each_others_shortcut_edits_and_resets() {
        let dir = TempSettingsDir::new("two-keys");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut a = V2SettingsRuntime::in_directory(&dir.0);
        let mut b = V2SettingsRuntime::in_directory(&dir.0);
        let ctrl = app.controller_mut();
        let prefs = ActionId::builtin("open_preferences");
        let bar = ActionId::builtin("open_command_bar");
        ctrl.rebind_shortcut_from_key(&mut a, prefs.as_str(), UiKey::Char('p'), shortcut_mods())
            .unwrap();
        ctrl.rebind_shortcut_from_key(&mut b, bar.as_str(), UiKey::Char('j'), shortcut_mods())
            .unwrap();
        let latest = V2SettingsRuntime::in_directory(&dir.0);
        for id in [&prefs, &bar] {
            assert!(latest.registry.has_explicit_override(id));
            assert!(b.registry.has_explicit_override(id));
        }
        ctrl.reset_shortcut_binding(&mut a, prefs.as_str()).unwrap();
        let latest = V2SettingsRuntime::in_directory(&dir.0);
        assert!(latest.registry.has_explicit_override(&bar));
        assert!(!latest.registry.has_explicit_override(&prefs));
    }

    #[test]
    fn n3x_failed_shortcut_save_keeps_registry_visible_and_reports_an_error() {
        let dir = TempSettingsDir::new("blocked-keys");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut rt = V2SettingsRuntime::in_directory(&dir.0);
        let prefs = ActionId::builtin("open_preferences");
        let path = rt.shortcuts_path.clone().unwrap();
        let ctrl = app.controller_mut();
        ctrl.rebind_shortcut_from_key(&mut rt, prefs.as_str(), UiKey::Char('p'), shortcut_mods())
            .unwrap();
        let before = rt.registry.effective_triggers(&prefs).to_vec();
        ctrl.set_settings_runtime(rt);
        fs::write(&path, b"{broken").unwrap();
        for action in [
            V2Action::ResetShortcut(prefs.as_str().to_owned()),
            V2Action::ResetAllShortcuts,
            V2Action::RebindShortcut {
                action_id: prefs.as_str().to_owned(),
                key: UiKey::Char('j'),
                mods: shortcut_mods(),
            },
        ] {
            let _ = ctrl.take_notices();
            ctrl.dispatch_actions(&[action]);
            assert!(
                ctrl.notices().iter().any(|n| n.contains("快捷键")),
                "{:?}",
                ctrl.notices()
            );
            assert_eq!(
                ctrl.settings_runtime.registry.effective_triggers(&prefs),
                before
            );
            assert_eq!(fs::read(&path).unwrap(), b"{broken");
        }
    }

    #[test]
    fn n3x_unrepresentable_modifier_does_not_bind_a_bare_key() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut rt = V2SettingsRuntime::in_memory();
        let prefs = ActionId::builtin("open_preferences");
        let mods = Modifiers {
            ctrl: cfg!(target_os = "macos"),
            meta: !cfg!(target_os = "macos"),
            ..Modifiers::default()
        };
        assert!(app
            .controller_mut()
            .rebind_shortcut_from_key(&mut rt, prefs.as_str(), UiKey::Char('j'), mods)
            .is_err());
        assert!(!rt.registry.has_explicit_override(&prefs));
    }

    #[test]
    fn preferences_audio_theme_and_shortcut_rebind_persist() {
        let dir = TempSettingsDir::new("prefs");
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let before = app.vm().audio_summary.clone();
        let mut runtime = V2SettingsRuntime::in_directory(&dir.0);

        app.controller_mut()
            .set_audio_preferences(
                &mut runtime,
                Some("ASIO".to_owned()),
                Some("Studio DAC".to_owned()),
                Some(96_000),
                Some(128),
            )
            .unwrap();
        assert_eq!(app.vm().settings.sample_rate, 96_000);
        assert_eq!(app.vm().settings.buffer_size, 128);
        assert_eq!(app.vm().settings.driver_name, "ASIO");
        assert_eq!(app.vm().settings.output_device, "Studio DAC");
        assert_eq!(app.vm().audio_summary, before);

        app.controller_mut()
            .set_theme_preference(&mut runtime, ThemeId::Tide)
            .unwrap();
        assert_eq!(app.workbench().workspace.theme, ThemeId::Tide);
        assert_eq!(app.workbench().workspace.craft_override, None);

        app.controller_mut()
            .set_control_craft_preference(&mut runtime, Some(ControlCraft::Letterpress))
            .unwrap();
        assert_eq!(
            app.workbench().workspace.craft_override,
            Some(ControlCraft::Letterpress)
        );
        app.controller_mut()
            .set_theme_preference(&mut runtime, ThemeId::Night)
            .unwrap();
        assert_eq!(
            app.workbench().workspace.craft_override,
            Some(ControlCraft::Letterpress),
            "switching themes must preserve explicit control craft override"
        );
        let reloaded_craft = V2SettingsRuntime::in_directory(&dir.0);
        assert_eq!(
            reloaded_craft.profile.control_craft,
            Some(ControlCraft::Letterpress)
        );
        app.dispatch_actions(&[V2Action::SetControlCraft(None)]);
        assert_eq!(app.workbench().workspace.craft_override, None);
        app.controller_mut()
            .set_control_craft_preference(&mut runtime, None)
            .unwrap();
        app.controller_mut()
            .set_theme_preference(&mut runtime, ThemeId::Tide)
            .unwrap();

        let bound = app
            .controller_mut()
            .rebind_shortcut_from_key(
                &mut runtime,
                "play_stop",
                UiKey::Char('k'),
                Modifiers {
                    ctrl: !cfg!(target_os = "macos"),
                    meta: cfg!(target_os = "macos"),
                    ..Modifiers::default()
                },
            )
            .unwrap();
        assert!(!bound.is_empty());

        // Verify persisted files reload cleanly
        let reloaded = V2SettingsRuntime::in_directory(&dir.0);
        assert_eq!(reloaded.profile.sample_rate, 96_000);
        assert_eq!(reloaded.profile.buffer_size, 128);
        assert_eq!(reloaded.profile.theme, ThemeId::Tide);
        assert_eq!(reloaded.profile.ambient_mode, AmbientMode::Calm);
        assert!(reloaded
            .registry
            .has_explicit_override(&ActionId::builtin("play_stop")));

        app.controller_mut()
            .reset_all_shortcut_bindings(&mut runtime)
            .unwrap();
        assert!(!runtime
            .registry
            .has_explicit_override(&ActionId::builtin("play_stop")));
    }

    #[test]
    fn n3r_settings_use_both_host_formats_but_only_clap_can_reload_by_slot() {
        use purloom_engine::{
            make_mock_descriptor, HostedPluginSlot, MockPluginBackend, PluginFault,
        };
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let tracks = ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .filter(|t| t.kind == purloom_core::TrackKind::AudioOrInstrument)
            .map(|t| t.id)
            .take(2)
            .collect::<Vec<_>>();
        for (i, format) in [PluginFormat::Vst3, PluginFormat::Clap]
            .into_iter()
            .enumerate()
        {
            let mut desc = make_mock_descriptor(1, "test.same", format, 0);
            desc.path = PathBuf::from("fixture.plugin");
            let mut backend = MockPluginBackend::new();
            backend.register_plugin(desc.clone(), 1.0);
            let mut slot = HostedPluginSlot::instantiate(
                41 + i as u64,
                tracks[i].0,
                1,
                &mut backend,
                desc,
                48_000,
                64,
            )
            .unwrap();
            slot.inject_fault(PluginFault::Crashed);
            slot.process_stereo(&mut [0.25; 64], &mut [0.5; 64]);
            ctrl.studio_mut()
                .attach_external_plugin_slot(tracks[i], slot)
                .unwrap();
        }
        ctrl.poll_and_sync(0.1);
        let slots = ctrl.poll_hosted_clap_slots(&ctrl.settings_runtime);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].slot_id, 42);
        let rows = &ctrl.vm().settings.clap_plugins;
        assert_eq!(rows.len(), 2);
        assert!(rows
            .iter()
            .any(|r| r.is_vst3 && r.slot_id == Some(41) && !r.reconnect_from_saved));
        assert!(rows.iter().any(|r| !r.is_vst3 && r.slot_id == Some(42)));
        ctrl.settings_runtime.last_scan_error = Some("EACCES".to_owned());
        ctrl.poll_and_sync(0.2);
        let summary = ctrl.vm().settings.clap_scan_summary.as_deref().unwrap();
        assert!(summary.contains("扫描失败") && summary.contains("EACCES"));
    }

    #[test]
    fn clap_hosted_direct_insert_and_fault_on_another_track_reload_only_that_instance() {
        use purloom_engine::{
            make_mock_descriptor, HostedPluginSlot, MockPluginBackend, PluginFault,
        };

        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        ctrl.settings_runtime = V2SettingsRuntime::in_memory();
        let tracks: Vec<_> = ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .filter(|t| t.kind == purloom_core::TrackKind::AudioOrInstrument)
            .take(2)
            .map(|t| t.id)
            .collect();
        let desc = make_mock_descriptor(1, "test.clap.same", PluginFormat::Clap, 0);
        ctrl.studio_mut()
            .set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(1.0));
        // Browser insertion skips the settings scan and its optional project-device link.
        let good = ctrl
            .insert_clap_plugin(desc.clone(), Some(tracks[0].0))
            .unwrap();
        let bad = good + 1;
        let mut backend = MockPluginBackend::new();
        backend.register_plugin(desc.clone(), 1.0);
        let mut slot =
            HostedPluginSlot::instantiate(bad, tracks[1].0, 1, &mut backend, desc, 48_000, 64)
                .unwrap();
        slot.inject_fault(PluginFault::Crashed);
        slot.process_stereo(&mut [0.25; 64], &mut [0.5; 64]);
        assert!(slot.is_auto_bypassed());
        ctrl.studio_mut()
            .attach_external_plugin_slot(tracks[1], slot)
            .unwrap();
        ctrl.poll_and_sync(0.1);
        let rows = &ctrl.vm().settings.clap_plugins;
        assert_eq!(
            rows.len(),
            2,
            "both instances must be visible without a cache"
        );
        assert_ne!(rows[0].name, rows[1].name, "distinguish the two tracks");
        assert!(matches!(rows[0].status,
            ClapPluginStatusVm::Crashed { slot_id, generation: 1, .. } if slot_id == bad
        ));
        assert!(matches!(rows[1].status,
            ClapPluginStatusVm::Ready { slot_id, generation: 1 } if slot_id == good
        ));
        let reload = rows[0].slot_id.unwrap();
        ctrl.dispatch_actions(&[V2Action::ReloadClapWorker(reload)]);
        ctrl.poll_and_sync(0.2);
        let rows = &ctrl.vm().settings.clap_plugins;
        for (id, expected) in [(good, 1), (bad, 2)] {
            assert_eq!(
                ctrl.studio().external_plugin_generation(id).unwrap().0,
                expected
            );
            assert!(rows.iter().any(|r| r.status
                == ClapPluginStatusVm::Ready {
                    slot_id: id,
                    generation: expected
                }));
        }
        assert!(ctrl.studio_mut().remove_external_plugin(bad));
        ctrl.poll_and_sync(0.3);
        assert_eq!(ctrl.vm().settings.clap_plugins.len(), 1);
        assert_eq!(ctrl.vm().settings.clap_plugins[0].slot_id, Some(good));
    }

    #[test]
    fn clap_hosted_bypass_must_not_disable_an_unrelated_project_device() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let device = ctrl
            .studio()
            .project()
            .tracks()
            .iter()
            .flat_map(|t| &t.devices)
            .find(|d| d.enabled)
            .unwrap()
            .id;
        let desc = purloom_engine::make_mock_descriptor(1, "test.clap.live", PluginFormat::Clap, 0);
        ctrl.studio_mut()
            .set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(2.0));
        let mut runtime = V2SettingsRuntime::in_memory();
        let track = TrackId(ctrl.vm().selected_track_id);
        ctrl.insert_clap_plugin_slot(&mut runtime, 101, track, desc, Some(device.0))
            .unwrap();
        ctrl.settings_runtime = runtime;
        let rev = ctrl.studio().revision();
        ctrl.dispatch_actions(&[V2Action::BypassClapSlot(101)]);
        assert!(ctrl.studio().project().device(device).unwrap().enabled);
        assert_eq!(ctrl.studio().revision(), rev);
        assert_eq!(
            ctrl.studio().external_plugin_status(101),
            Some(PluginStatus::Ready)
        );
        assert!(ctrl.last_error().is_some_and(|e| e.contains("旁通")));
    }

    #[test]
    fn clap_hosted_stale_actions_do_not_reload_a_reused_vst3_slot() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        let track = TrackId(ctrl.vm().selected_track_id);
        let desc = purloom_engine::make_mock_descriptor(1, "test.fx", PluginFormat::Clap, 0);
        ctrl.studio_mut()
            .set_plugin_worker_spec(&desc.stable_id, WorkerPluginSpec::Gain(1.0));
        let mut runtime = V2SettingsRuntime::in_memory();
        ctrl.insert_clap_plugin_slot(&mut runtime, 101, track, desc, None)
            .unwrap();
        ctrl.settings_runtime = runtime;
        assert!(ctrl.studio_mut().remove_external_plugin(101));
        let replacement = purloom_engine::make_mock_descriptor(2, "test.fx", PluginFormat::Vst3, 0);
        ctrl.studio_mut()
            .insert_external_plugin(101, track, replacement)
            .unwrap();
        ctrl.dispatch_actions(&[V2Action::ReloadClapWorker(101)]);
        assert_eq!(ctrl.studio().external_plugin_generation(101).unwrap().0, 1);
        assert!(ctrl
            .poll_hosted_clap_slots(&ctrl.settings_runtime)
            .is_empty());
        assert!(ctrl.last_error().is_some());
    }

    #[test]
    fn n3l_rescan_does_not_publish_inside_the_ui_action() {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let ctrl = app.controller_mut();
        ctrl.settings_runtime.profile.include_default_clap_paths = false;
        ctrl.settings_runtime.profile.clap_search_paths.clear();
        assert!(ctrl.settings_runtime.scan_cache_path.is_none());
        ctrl.dispatch_actions(&[V2Action::RescanClapPlugins]);
        assert!(ctrl.settings_runtime.last_scan_report.is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while ctrl.settings_runtime.last_scan_report.is_none() {
            assert!(Instant::now() < deadline, "{:?}", ctrl.last_error());
            ctrl.poll_and_sync(1.0);
            std::thread::yield_now();
        }
        let report = ctrl.settings_runtime.last_scan_report.as_ref().unwrap();
        assert_eq!(report.discovered_candidates, 0);
    }

    #[test]
    fn clap_scan_quarantine_and_worker_reload_work_end_to_end() {
        let dir = TempSettingsDir::new("clap");
        let clap_dir = dir.0.join("clap");
        fs::create_dir_all(&clap_dir).unwrap();
        let good_clap = clap_dir.join("GoodSynth.clap");
        let bad_clap = clap_dir.join("BrokenVerb.clap");
        fs::write(&good_clap, b"mock-clap-good").unwrap();
        fs::write(&bad_clap, b"mock-clap-bad").unwrap();

        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut runtime = V2SettingsRuntime::in_directory(&dir.0);
        runtime.profile.clap_search_paths = vec![clap_dir.clone()];
        runtime.profile.include_default_clap_paths = false;

        let config = ScannerConfig::only_paths(vec![clap_dir])
            .with_cache_path(runtime.scan_cache_path.as_ref().unwrap());
        let report = app
            .controller_mut()
            .scan_clap_plugins_with_probe(
                &mut runtime,
                config,
                StubProbe {
                    fail_match: "BrokenVerb".to_owned(),
                },
            )
            .unwrap();
        assert_eq!(report.verified.len(), 1);
        assert_eq!(report.quarantined.len(), 1);

        let removed = app
            .controller_mut()
            .unquarantine_clap_plugin(&mut runtime, &bad_clap)
            .unwrap();
        assert!(removed);
        assert!(runtime.scan_cache.quarantined_plugins().is_empty());

        // Hosted CLAP worker insertion and generation-fenced reload
        let desc = report.verified[0].clone();
        app.controller_mut()
            .studio_mut()
            .set_plugin_worker_spec(desc.stable_id.clone(), WorkerPluginSpec::Gain(1.0));
        let track_id = TrackId(app.vm().selected_track_id);
        let fence1 = app
            .controller_mut()
            .insert_clap_plugin_slot(&mut runtime, 101, track_id, desc, None)
            .unwrap();
        assert_eq!(fence1.worker_generation.0, 1);

        let slots = app.controller().poll_hosted_clap_slots(&runtime);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].status, PluginStatus::Ready);

        let fence2 = app
            .controller_mut()
            .reload_clap_plugin_worker(&runtime, 101)
            .unwrap();
        assert_eq!(fence2.worker_generation.0, 2);
    }

    #[test]
    fn create_theme_from_current_backdrop_and_profile_restore_persist_cleanly() {
        let dir = TempSettingsDir::new("theme_center_persist");
        let studio = Studio::create_starter(dir.0.join("proj"), Services::headless()).unwrap();
        let mut ctrl = V2Controller::new(
            studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        ctrl.settings_runtime = V2SettingsRuntime::in_directory(&dir.0);

        // Apply Tide + Frost craft + GradientWave backdrop, then Create Theme from Current.
        ctrl.dispatch_actions(&[
            V2Action::SetTheme(ThemeId::Tide),
            V2Action::SetControlCraft(Some(ControlCraft::Frost)),
            V2Action::SetBackdropPreset(purloom_features::BackdropPresetKind::GradientWave),
            V2Action::CreateThemeFromCurrent,
        ]);
        assert!(
            ctrl.last_error().is_none(),
            "CreateThemeFromCurrent must succeed: {:?}",
            ctrl.last_error()
        );
        let saved_path = ctrl
            .settings_runtime
            .profile
            .custom_theme_path
            .clone()
            .expect("custom_theme_path must be persisted");
        assert!(
            saved_path.is_file(),
            "created theme JSON must exist on disk"
        );
        assert!(
            ctrl.workbench().workspace.custom_theme_pack.is_some(),
            "created theme pack must be active"
        );
        assert_eq!(
            ctrl.workbench().workspace.craft_override,
            Some(ControlCraft::Frost)
        );

        // Simulate startup restore in a fresh controller using reloaded runtime.
        let reloaded_rt = V2SettingsRuntime::in_directory(&dir.0);
        assert_eq!(
            reloaded_rt.profile.custom_theme_path.as_ref(),
            Some(&saved_path)
        );
        assert_eq!(reloaded_rt.profile.control_craft, Some(ControlCraft::Frost));

        let fresh_studio =
            Studio::create_starter(dir.0.join("proj_fresh"), Services::headless()).unwrap();
        let mut fresh_ctrl = V2Controller::new(
            fresh_studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        fresh_ctrl.apply_settings_profile_to_runtime(&reloaded_rt);
        assert_eq!(fresh_ctrl.workbench().workspace.theme, ThemeId::Tide);
        assert_eq!(
            fresh_ctrl.workbench().workspace.craft_override,
            Some(ControlCraft::Frost)
        );
        assert!(
            fresh_ctrl.workbench().workspace.custom_theme_pack.is_some(),
            "restarted controller must restore custom_theme_pack from custom_theme_path"
        );

        // Apply curated craft pack & verify persistence restore too.
        fresh_ctrl.settings_runtime = V2SettingsRuntime::in_directory(&dir.0);
        fresh_ctrl.dispatch_actions(&[
            V2Action::SetControlCraft(None),
            V2Action::ApplyCuratedTheme(CuratedThemeKind::AnodizedAluminum),
        ]);
        assert_eq!(
            fresh_ctrl.workbench().workspace.active_theme_name(),
            "Anodized Aluminum"
        );
        assert_eq!(
            fresh_ctrl
                .workbench()
                .workspace
                .active_craft()
                .control_craft,
            ControlCraft::Anodized
        );
        let curated_rt = V2SettingsRuntime::in_directory(&dir.0);
        assert_eq!(
            curated_rt.profile.custom_theme_id.as_deref(),
            Some("anodized_aluminum")
        );
        assert!(curated_rt.profile.custom_theme_path.is_none());
    }

    #[test]
    fn restarted_and_imported_image_theme_preserves_backdrop_on_create_theme_from_current() {
        let dir = TempSettingsDir::new("image_theme_roundtrip");
        let img_path = dir.0.join("ocean_custom.png");
        let scene = purloom_gfx::Scene::new(32, 32, purloom_gfx::Color::rgb(0x1E, 0x48, 0x72));
        let png = purloom_gfx::rasterize(&scene)
            .expect("rasterize test png")
            .encode_png()
            .expect("encode test png");
        fs::write(&img_path, png).unwrap();

        let studio = Studio::create_starter(dir.0.join("proj"), Services::headless()).unwrap();
        let mut ctrl = V2Controller::new(
            studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        ctrl.settings_runtime = V2SettingsRuntime::in_directory(&dir.0);
        ctrl.dispatch_actions(&[
            V2Action::SetTheme(ThemeId::Tide),
            V2Action::SetControlCraft(Some(ControlCraft::Anodized)),
            V2Action::SetCustomBackdropImage {
                path: Some(img_path.clone()),
            },
            V2Action::CreateThemeFromCurrent,
        ]);
        assert!(ctrl.last_error().is_none(), "{:?}", ctrl.last_error());
        let saved_json = ctrl
            .settings_runtime
            .profile
            .custom_theme_path
            .clone()
            .expect("saved json path");

        // Restart into fresh controller via apply_settings_profile_to_runtime
        let reloaded_rt = V2SettingsRuntime::in_directory(&dir.0);
        let fresh_studio =
            Studio::create_starter(dir.0.join("proj_restart"), Services::headless()).unwrap();
        let mut restarted = V2Controller::new(
            fresh_studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        restarted.apply_settings_profile_to_runtime(&reloaded_rt);
        restarted.settings_runtime = reloaded_rt;
        assert!(restarted
            .workbench()
            .workspace
            .custom_backdrop_image
            .is_some());
        assert!(restarted.custom_backdrop_source_path.is_some());

        restarted.dispatch_actions(&[V2Action::CreateThemeFromCurrent]);
        assert!(
            restarted.last_error().is_none(),
            "{:?}",
            restarted.last_error()
        );
        assert!(
            restarted
                .workbench()
                .workspace
                .custom_backdrop_image
                .is_some(),
            "CreateThemeFromCurrent after restart must preserve image backdrop"
        );
        let pack_after_restart = restarted
            .workbench()
            .workspace
            .custom_theme_pack
            .as_ref()
            .expect("active custom pack");
        assert!(
            matches!(
                pack_after_restart.backdrop,
                Some(BackdropSpec::Image { .. })
            ),
            "expected BackdropSpec::Image, got {:?}",
            pack_after_restart.backdrop
        );

        // ImportCustomTheme into a clean controller and run CreateThemeFromCurrent
        let import_studio =
            Studio::create_starter(dir.0.join("proj_import"), Services::headless()).unwrap();
        let mut importer = V2Controller::new(
            import_studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        importer.settings_runtime = V2SettingsRuntime::in_directory(&dir.0);
        importer.dispatch_actions(&[
            V2Action::ImportCustomTheme {
                path: Some(saved_json),
            },
            V2Action::CreateThemeFromCurrent,
        ]);
        assert!(
            importer.last_error().is_none(),
            "{:?}",
            importer.last_error()
        );
        assert!(importer
            .workbench()
            .workspace
            .custom_backdrop_image
            .is_some());
        assert!(matches!(
            importer
                .workbench()
                .workspace
                .custom_theme_pack
                .as_ref()
                .and_then(|p| p.backdrop.as_ref()),
            Some(BackdropSpec::Image { .. })
        ));

        // Switching back to a non-image theme clears custom_backdrop_source_path
        importer.dispatch_actions(&[V2Action::SetTheme(ThemeId::Day)]);
        assert!(importer.custom_backdrop_source_path.is_none());
        assert!(importer
            .workbench()
            .workspace
            .custom_backdrop_image
            .is_none());
    }

    #[test]
    fn repeated_create_theme_from_current_and_curated_craft_reset_behave_cleanly() {
        let dir = TempSettingsDir::new("repeat_create_and_curated");
        let studio = Studio::create_starter(dir.0.join("proj"), Services::headless()).unwrap();
        let mut ctrl = V2Controller::new(
            studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        ctrl.settings_runtime = V2SettingsRuntime::in_directory(&dir.0);

        // Clicking a curated card clears an active craft_override
        ctrl.dispatch_actions(&[
            V2Action::SetControlCraft(Some(ControlCraft::Anodized)),
            V2Action::ApplyCuratedTheme(CuratedThemeKind::LetterpressCotton),
        ]);
        assert_eq!(ctrl.workbench().workspace.craft_override, None);
        assert_eq!(ctrl.settings_runtime.profile.control_craft, None);
        assert_eq!(
            ctrl.workbench().workspace.active_craft().control_craft,
            ControlCraft::Letterpress
        );

        // Repeated CreateThemeFromCurrent keeps names and IDs clean and bounded
        ctrl.dispatch_actions(&[
            V2Action::SetTheme(ThemeId::Tide),
            V2Action::SetControlCraft(Some(ControlCraft::Anodized)),
        ]);
        for n in 1..=6_u32 {
            ctrl.dispatch_actions(&[V2Action::CreateThemeFromCurrent]);
            assert!(ctrl.last_error().is_none(), "{:?}", ctrl.last_error());
            let pack = ctrl
                .workbench()
                .workspace
                .custom_theme_pack
                .as_ref()
                .expect("created pack");
            assert!(
                !pack.name.contains("Custom Custom"),
                "compounded name at #{n}: {}",
                pack.name
            );
            assert!(
                pack.id.len() <= 64,
                "unbounded pack id at #{n}: {} ({})",
                pack.id,
                pack.id.len()
            );
            let expected = if n == 1 {
                "Custom Tide (Anodized)".to_owned()
            } else {
                format!("Custom Tide (Anodized #{n})")
            };
            assert_eq!(pack.name, expected);
        }
    }

    #[test]
    fn utf8_custom_theme_names_create_from_current_without_panic() {
        let dir = TempSettingsDir::new("utf8_theme_create");
        let studio = Studio::create_starter(dir.0.join("proj"), Services::headless()).unwrap();
        let mut ctrl = V2Controller::new(
            studio,
            None,
            true,
            Box::new(crate::lifecycle::QueuedV2Dialogs::default()),
        );
        ctrl.settings_runtime = V2SettingsRuntime::in_directory(&dir.0);

        let cjk_json_path = dir.0.join("blue_ocean_cjk.json");
        let cjk_json = r#"{
  "schema_version": 1,
  "id": "blue_ocean_cjk",
  "name": "蓝色海洋",
  "base_preset": "Tide",
  "control_craft": "glaze"
}"#;
        fs::write(&cjk_json_path, cjk_json).unwrap();

        ctrl.dispatch_actions(&[V2Action::ImportCustomTheme {
            path: Some(cjk_json_path),
        }]);
        assert!(ctrl.last_error().is_none(), "{:?}", ctrl.last_error());
        assert_eq!(ctrl.workbench().workspace.active_theme_name(), "蓝色海洋");

        for n in 1..=3_u32 {
            ctrl.dispatch_actions(&[V2Action::CreateThemeFromCurrent]);
            assert!(ctrl.last_error().is_none(), "{:?}", ctrl.last_error());
            let pack = ctrl
                .workbench()
                .workspace
                .custom_theme_pack
                .as_ref()
                .expect("created pack");
            let expected = if n == 1 {
                "Custom 蓝色海洋 (Glaze)".to_owned()
            } else {
                format!("Custom 蓝色海洋 (Glaze #{n})")
            };
            assert_eq!(pack.name, expected);
            assert!(!pack.name.contains("Custom Custom"));
            assert!(
                pack.id.is_ascii()
                    && pack.id.starts_with("custom_")
                    && pack
                        .id
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "unsafe slug id: {}",
                pack.id
            );
            let saved_path = ctrl
                .settings_runtime
                .profile
                .custom_theme_path
                .as_deref()
                .expect("saved custom_theme_path");
            let reloaded = ThemeManifest::load_from_path(saved_path)
                .expect("saved UTF-8 theme pack must reload cleanly");
            assert_eq!(reloaded.pack.name, expected);
            assert_eq!(reloaded.pack.id, pack.id);
        }

        let mixed_json_path = dir.0.join("mixed_cjk_emoji.json");
        let mixed_json = r#"{
  "schema_version": 1,
  "id": "mixed_cjk_emoji",
  "name": "Custom 蓝色海洋 🌊 (Glaze)",
  "base_preset": "Tide",
  "control_craft": "frost"
}"#;
        fs::write(&mixed_json_path, mixed_json).unwrap();

        ctrl.dispatch_actions(&[V2Action::ImportCustomTheme {
            path: Some(mixed_json_path),
        }]);
        assert!(ctrl.last_error().is_none(), "{:?}", ctrl.last_error());

        for n in 1..=2_u32 {
            ctrl.dispatch_actions(&[V2Action::CreateThemeFromCurrent]);
            assert!(ctrl.last_error().is_none(), "{:?}", ctrl.last_error());
            let pack = ctrl
                .workbench()
                .workspace
                .custom_theme_pack
                .as_ref()
                .expect("created mixed pack");
            let expected = if n == 1 {
                "Custom 蓝色海洋 🌊 (Frost)".to_owned()
            } else {
                format!("Custom 蓝色海洋 🌊 (Frost #{n})")
            };
            assert_eq!(pack.name, expected);
            assert!(!pack.name.contains("Custom Custom"));
            assert!(
                pack.id.is_ascii()
                    && pack.id.starts_with("custom_")
                    && pack
                        .id
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "unsafe mixed slug id: {}",
                pack.id
            );
            let saved_path = ctrl
                .settings_runtime
                .profile
                .custom_theme_path
                .as_deref()
                .expect("saved mixed custom_theme_path");
            let reloaded = ThemeManifest::load_from_path(saved_path)
                .expect("saved mixed UTF-8 theme pack must reload cleanly");
            assert_eq!(reloaded.pack.name, expected);
            assert_eq!(reloaded.pack.id, pack.id);
        }
    }
}

#[cfg(test)]
mod selected_insert_controller_tests {
    use crate::studio::Services;
    use crate::v2_app::V2HeadlessApp;
    use purloom_audio_io::ContentDigest;
    use purloom_core::{Command, History, SavedInsert, SavedInsertFormat, TrackId, TrackKind};
    use purloom_features::dialogs_settings::SettingsTab;
    use purloom_features::V2Action;

    fn put(app: &mut V2HeadlessApp, track: TrackId, slot_id: u64, format: SavedInsertFormat) {
        let bytes = slot_id.to_le_bytes();
        let insert = SavedInsert {
            slot_id,
            format,
            stable_id: format!("test.unscanned.{slot_id}"),
            name: format!("未连接音源 {slot_id}"),
            version: "1.0".into(),
            binary_hash: [77; 32],
            state_hash: *ContentDigest::from_bytes(&bytes).as_bytes(),
            state: std::sync::Arc::from(bytes.as_slice()),
        };
        assert!(
            app.studio_mut()
                .commit(Command::SetSavedInsert {
                    track,
                    insert: Some(insert)
                })
                .changed
        );
    }

    fn song() -> (V2HeadlessApp, TrackId, TrackId) {
        let mut app = V2HeadlessApp::new_starter(Services::headless()).unwrap();
        let mut tracks = app
            .studio()
            .project()
            .tracks()
            .iter()
            .filter(|track| track.kind == TrackKind::AudioOrInstrument)
            .map(|track| track.id);
        let a = tracks.next().unwrap();
        let b = tracks.next().unwrap();
        put(&mut app, a, 901, SavedInsertFormat::Vst3);
        put(&mut app, b, 902, SavedInsertFormat::Clap);
        app.workbench_mut()
            .open_preferences_tab(SettingsTab::Extensions);
        app.dispatch_actions(&[V2Action::SelectTrack(a.0)]);
        (app, a, b)
    }

    fn check_card(app: &V2HeadlessApp, track: TrackId, slot_id: u64) {
        let card = app
            .vm()
            .settings
            .selected_insert
            .as_ref()
            .expect("selected insert");
        assert_eq!(
            (app.vm().selected_track_id, card.track, card.slot_id),
            (track.0, track.0, slot_id)
        );
        assert_eq!(
            card.track_name,
            app.studio().project().track(track).unwrap().name
        );
        assert_eq!(
            card.plugin_name,
            app.studio().project().saved_insert(track).unwrap().name
        );
        assert!(card.saved && !card.connected && !card.can_snapshot && !card.busy);
        assert!(!app.studio().saved_insert_connected(track));
        assert!(!app.studio().insert_job_pending());
        assert!(app.studio().external_plugin_slot_latencies().is_empty());
    }

    fn rejected(app: &mut V2HeadlessApp, actions: &[V2Action]) {
        let before = app.studio().project().snapshot();
        let revision = app.studio().revision();
        let undo = app.studio().history().undo_len();
        app.dispatch_actions(actions);
        assert_eq!(app.studio().project(), &before, "{actions:?}");
        assert_eq!(app.studio().revision(), revision);
        assert_eq!(app.studio().history().undo_len(), undo);
        assert!(!app.studio().insert_job_pending());
        assert!(app.studio().external_plugin_slot_latencies().is_empty());
    }

    #[test]
    fn selected_insert_controller_requires_a_real_local_match_and_live_worker() {
        let (mut app, a, b) = song();
        for (track, slot_id) in [(a, 901), (b, 902)] {
            app.dispatch_actions(&[V2Action::SelectTrack(track.0)]);
            check_card(&app, track, slot_id);
            for action in [
                V2Action::RestoreSavedInsert {
                    track: track.0,
                    slot_id,
                },
                V2Action::SnapshotExternalInsert {
                    track: track.0,
                    slot_id,
                },
            ] {
                let notices = app.controller().notices().len();
                rejected(&mut app, &[action]);
                assert!(
                    app.controller().notices().len() > notices,
                    "missing explanation for unavailable plugin"
                );
                check_card(&app, track, slot_id);
            }
        }
    }

    #[test]
    fn selected_insert_controller_revalidates_track_and_slot_before_one_undoable_forget() {
        let (mut app, a, b) = song();
        check_card(&app, a, 901);
        let forget = |track: TrackId, slot_id| V2Action::ForgetSavedInsert {
            track: track.0,
            slot_id,
        };
        rejected(&mut app, &[V2Action::SelectTrack(b.0), forget(a, 901)]);
        check_card(&app, b, 902);
        rejected(&mut app, &[forget(a, 901)]);
        rejected(&mut app, &[forget(TrackId(u64::MAX), 902)]);
        rejected(&mut app, &[forget(b, 901)]);
        app.dispatch_actions(&[V2Action::SelectTrack(a.0)]);
        check_card(&app, a, 901);
        put(&mut app, a, 903, SavedInsertFormat::Vst3);
        rejected(&mut app, &[forget(a, 901)]);
        check_card(&app, a, 903);

        let before = app.studio().project().snapshot();
        let mut without = before.snapshot();
        History::new()
            .do_changes(
                &mut without,
                Command::SetSavedInsert {
                    track: a,
                    insert: None,
                },
            )
            .unwrap();
        let undo = app.studio().history().undo_len();
        app.dispatch_actions(&[forget(a, 903), forget(a, 903)]);
        assert_eq!(app.studio().project(), &without);
        assert_eq!(app.studio().history().undo_len(), undo + 1);
        assert!(app.vm().settings.selected_insert.is_none());
        app.dispatch_actions(&[V2Action::Undo]);
        assert_eq!(app.studio().project(), &before);
        assert_eq!(app.studio().history().undo_len(), undo);
        assert_eq!(app.studio().history().redo_len(), 1);
        check_card(&app, a, 903);
        app.dispatch_actions(&[V2Action::Redo]);
        assert_eq!(app.studio().project(), &without);
        assert!(app.vm().settings.selected_insert.is_none());
        app.dispatch_actions(&[V2Action::SelectTrack(b.0)]);
        check_card(&app, b, 902);
    }
}
