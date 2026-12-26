//! Non-blurred modal dialogs & inline plugin crash banner for Purloom Studio v2:
//! - `SettingsModal`: `General`, `Audio`, `Shortcuts`, `Theme`, `Extensions / CLAP`
//! - `CrashRecoveryModal`: startup recovery journal prompt (recover or discard the last session)
//! - `ClapCrashBanner`: inline worker fault banner (`Plugin X crashed — Reload | Bypass | Details`)
//!
//! All cards render opaque/crisp with subtle `E4Float` drop shadows and zero `Backdrop::Blur`
//! over readable body text.

use std::sync::Arc;

mod shortcut_labels;

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, AmbientMode, BackdropShaderKind, BackdropSpec, ClipHue, ControlCraft,
    CuratedThemeKind, CursorIcon, Dismiss, HitRegion, HitStack, InputState, Key, Modifiers,
    OverlayEntry, OverlayId, OverlayStack, Palette, Sense, TextAlign, ThemeCraft, ThemeId,
    WidgetId, Workspace, ZLayer, ELLIPSIS,
};
use purloom_widgets::{
    draw_clip, draw_float_glass, draw_icon, draw_knob, draw_pill_button, draw_seam,
    draw_search_field, draw_select_chip, draw_sheet, draw_toggle_switch, draw_well,
    draw_well_crafted, ClipContent, ClipSpec, FloatGlassOptions, Icon, KnobSpec, KnobStyle,
    MiniMidiNote, PaintCtx, PillVariant, WidgetState,
};

pub const OVL_SETTINGS_MODAL: OverlayId = OverlayId(1_000_020);
pub const OVL_CRASH_RECOVERY_MODAL: OverlayId = OverlayId(1_000_021);

pub const ID_SETTINGS_BG: WidgetId = WidgetId::named("settings.modal.bg");
const ID_SETTINGS_PANEL: WidgetId = WidgetId::named("settings.modal.panel");
pub const ID_SETTINGS_CLOSE: WidgetId = WidgetId::named("settings.modal.close");
pub const ID_SETTINGS_DONE: WidgetId = WidgetId::named("settings.modal.done");
pub const ID_SETTINGS_TAB_BASE: WidgetId = WidgetId::named("settings.tab");

// General tab
pub const ID_SETTINGS_AUTOSAVE_TOGGLE: WidgetId = WidgetId::named("settings.general.autosave");
pub const ID_SETTINGS_AUTOSAVE_INTERVAL: WidgetId = WidgetId::named("settings.general.interval");
pub const ID_SETTINGS_RECOVERY_TOGGLE: WidgetId = WidgetId::named("settings.general.recovery");
pub const ID_SETTINGS_WELCOME_TOGGLE: WidgetId = WidgetId::named("settings.general.welcome");
pub const ID_SETTINGS_CLIP_FADES_TOGGLE: WidgetId = WidgetId::named("settings.general.clip_fades");

// Audio tab
pub const ID_SETTINGS_AUDIO_DRIVER: WidgetId = WidgetId::named("settings.audio.driver");
pub const ID_SETTINGS_AUDIO_DEVICE: WidgetId = WidgetId::named("settings.audio.device");
pub const ID_SETTINGS_AUDIO_SR_BASE: WidgetId = WidgetId::named("settings.audio.sr");
pub const ID_SETTINGS_AUDIO_BUF_BASE: WidgetId = WidgetId::named("settings.audio.buf");
pub const ID_SETTINGS_METRONOME_VOL_DOWN: WidgetId = WidgetId::named("settings.audio.met_down");
pub const ID_SETTINGS_METRONOME_VOL_UP: WidgetId = WidgetId::named("settings.audio.met_up");
pub const ID_SETTINGS_METRONOME_MUTE: WidgetId = WidgetId::named("settings.audio.met_mute");
pub const ID_SETTINGS_METRONOME_ROUTING: WidgetId = WidgetId::named("settings.audio.met_routing");
pub const ID_SETTINGS_COUNT_IN: WidgetId = WidgetId::named("settings.audio.count_in");
pub const ID_SETTINGS_DAG_WORKERS: WidgetId = WidgetId::named("settings.audio.dag_workers");

// Shortcuts tab
pub const ID_SETTINGS_SHORTCUT_SEARCH: WidgetId = WidgetId::named("settings.shortcuts.search");
pub const ID_SETTINGS_SHORTCUT_SEARCH_CLEAR: WidgetId =
    WidgetId::named("settings.shortcuts.search_clear");
pub const ID_SETTINGS_SHORTCUT_SCOPE_BASE: WidgetId = WidgetId::named("settings.shortcuts.scope");
pub const ID_SETTINGS_SHORTCUT_REBIND_BASE: WidgetId = WidgetId::named("settings.shortcuts.rebind");
pub const ID_SETTINGS_SHORTCUT_RESET_BASE: WidgetId = WidgetId::named("settings.shortcuts.reset");
pub const ID_SETTINGS_SHORTCUT_RESET_ALL: WidgetId =
    WidgetId::named("settings.shortcuts.reset_all");

// Theme tab
pub const ID_SETTINGS_THEME_CARD_BASE: WidgetId = WidgetId::named("settings.theme.card");
pub const ID_SETTINGS_CRAFT_BASE: WidgetId = WidgetId::named("settings.theme.craft");
pub const ID_SETTINGS_BACKDROP_PRESET_BASE: WidgetId =
    WidgetId::named("settings.theme.backdrop_preset");
pub const ID_SETTINGS_THEME_BACKDROP_IMAGE: WidgetId =
    WidgetId::named("settings.theme.backdrop_image");
pub const ID_SETTINGS_THEME_IMPORT_JSON: WidgetId = WidgetId::named("settings.theme.import_json");
pub const ID_SETTINGS_THEME_CREATE_FROM_CURRENT: WidgetId =
    WidgetId::named("settings.theme.create_from_current");
pub const ID_SETTINGS_AMBIENT_MODE: WidgetId = WidgetId::named("settings.theme.ambient");
pub const ID_SETTINGS_REDUCED_MOTION: WidgetId = WidgetId::named("settings.theme.reduced_motion");
pub const ID_SETTINGS_REDUCE_TRANSPARENCY: WidgetId =
    WidgetId::named("settings.theme.reduce_transparency");

// Extensions / CLAP tab
const ID_SETTINGS_INSERT_CARD: WidgetId = WidgetId::named("settings.insert.card");
pub const ID_SETTINGS_INSERT_SNAPSHOT: WidgetId = WidgetId::named("settings.insert.snapshot");
pub const ID_SETTINGS_INSERT_RESTORE: WidgetId = WidgetId::named("settings.insert.restore");
pub const ID_SETTINGS_INSERT_FORGET: WidgetId = WidgetId::named("settings.insert.forget");
pub const ID_SETTINGS_INSERT_RELEASE: WidgetId = WidgetId::named("settings.insert.release");
pub const ID_SETTINGS_INSERT_CANCEL: WidgetId = WidgetId::named("settings.insert.cancel");
pub const ID_SETTINGS_INSERT_CONFIRM: WidgetId = WidgetId::named("settings.insert.confirm");
pub const ID_SETTINGS_ADD_FOLDER: WidgetId = WidgetId::named("settings.folder.add");
pub const ID_SETTINGS_PREV_FOLDER: WidgetId = WidgetId::named("settings.folder.previous");
pub const ID_SETTINGS_NEXT_FOLDER: WidgetId = WidgetId::named("settings.folder.next");
pub const ID_SETTINGS_CLAP_DEFAULT_PATHS: WidgetId = WidgetId::named("settings.clap.default_paths");
pub const ID_SETTINGS_CLAP_REMOVE_PATH_BASE: WidgetId =
    WidgetId::named("settings.clap.remove_path");
pub const ID_SETTINGS_CLAP_RESCAN: WidgetId = WidgetId::named("settings.clap.rescan");
pub const ID_SETTINGS_PLUGIN_INSERT: WidgetId = WidgetId::named("settings.plugin.insert");
pub const ID_SETTINGS_PLUGIN_PREVIOUS: WidgetId = WidgetId::named("settings.plugin.previous");
pub const ID_SETTINGS_PLUGIN_NEXT: WidgetId = WidgetId::named("settings.plugin.next");
pub const ID_SETTINGS_CLAP_RELOAD_BASE: WidgetId = WidgetId::named("settings.clap.reload");
pub const ID_SETTINGS_CLAP_UNQUARANTINE_BASE: WidgetId =
    WidgetId::named("settings.clap.unquarantine");

// Crash Recovery modal
pub const ID_RECOVERY_BG: WidgetId = WidgetId::named("recovery.modal.bg");
pub const ID_RECOVERY_RECOVER: WidgetId = WidgetId::named("recovery.modal.recover");
pub const ID_RECOVERY_DISCARD: WidgetId = WidgetId::named("recovery.modal.discard");

// Inline CLAP Crash Banner
pub const ID_CLAP_BANNER_BG: WidgetId = WidgetId::named("clap_banner.bg");
pub const ID_CLAP_BANNER_RELOAD: WidgetId = WidgetId::named("clap_banner.reload");
pub const ID_CLAP_BANNER_BYPASS: WidgetId = WidgetId::named("clap_banner.bypass");
pub const ID_CLAP_BANNER_DETAILS: WidgetId = WidgetId::named("clap_banner.details");
pub const ID_CLAP_BANNER_DISMISS: WidgetId = WidgetId::named("clap_banner.dismiss");

pub const SETTINGS_SAMPLE_RATES: &[u32] = &[44_100, 48_000, 96_000];
pub const SETTINGS_BUFFER_SIZES: &[u32] = &[64, 128, 256, 512, 1024];
pub const SHORTCUT_SCOPES: &[&str] = &[
    "All",
    "Global",
    "Arrangement",
    "Launcher",
    "Mixer",
    "Piano Roll",
    "Graph",
    "Automation",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BackdropPresetKind {
    Auto,
    TideOcean,
    GradientWave,
    Solid,
}

impl BackdropPresetKind {
    pub const ALL: [Self; 4] = [Self::Auto, Self::TideOcean, Self::GradientWave, Self::Solid];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::TideOcean => "海面",
            Self::GradientWave => "波纹",
            Self::Solid => "纯色",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeCardKind {
    BuiltIn(ThemeId),
    Curated(CuratedThemeKind),
    CustomActive(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsTab {
    #[default]
    General,
    Audio,
    Shortcuts,
    Theme,
    Extensions,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Audio,
        Self::Shortcuts,
        Self::Theme,
        Self::Extensions,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Audio => "音频",
            Self::Shortcuts => "快捷键",
            Self::Theme => "主题与外观",
            Self::Extensions => "扩展与插件",
        }
    }

    pub const fn icon(self) -> Icon {
        match self {
            Self::General => Icon::LayoutEdit,
            Self::Audio => Icon::WaveSine,
            Self::Shortcuts => Icon::Pointer,
            Self::Theme => Icon::Synth,
            Self::Extensions => Icon::Link,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsModalState {
    pub open: bool,
    pub tab: SettingsTab,
    pub shortcut_query: String,
    pub shortcut_scope: usize,
    pub capturing_action_id: Option<String>,
    pub scroll_y: f32,
    pending_release: Option<SelectedInsertVm>,
    plugin_page: usize,
    plugin_folder: usize,
    pub plugin_picker_epoch: u64,
}

impl SettingsModalState {
    pub(super) fn retain_insert_release(&mut self, selected: Option<&SelectedInsertVm>) {
        if !self.open
            || self.tab != SettingsTab::Extensions
            || self.pending_release.as_ref() != selected
        {
            self.pending_release = None;
        }
    }

    pub fn select_plugin_folder(&mut self, index: usize) {
        self.plugin_folder = index;
    }

    pub fn invalidate_plugin_picker(&mut self) {
        self.plugin_picker_epoch = self.plugin_picker_epoch.wrapping_add(1);
    }

    pub fn open_tab(&mut self, tab: SettingsTab) {
        self.invalidate_plugin_picker();
        self.plugin_folder = 0;
        self.plugin_page = 0;
        self.pending_release = None;
        self.open = true;
        self.tab = tab;
        self.capturing_action_id = None;
        self.scroll_y = 0.0;
    }

    pub fn close(&mut self) {
        self.invalidate_plugin_picker();
        self.pending_release = None;
        self.open = false;
        self.capturing_action_id = None;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutEntryVm {
    pub action_id: String,
    pub label: String,
    pub group: String,
    pub scope: String,
    pub binding: String,
    pub customized: bool,
    pub conflict: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClapPluginStatusVm {
    Verified,
    Ready {
        slot_id: u64,
        generation: u64,
    },
    Bypassed {
        slot_id: u64,
        generation: u64,
    },
    Crashed {
        slot_id: u64,
        generation: u64,
        detail: String,
    },
    Quarantined {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClapPluginEntryVm {
    pub stable_id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub path: String,
    pub slot_id: Option<u64>,
    pub status: ClapPluginStatusVm,
    pub is_vst3: bool,
    pub reconnect_from_saved: bool,
    pub insert: Option<ScannedInsertVm>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScannedInsertVm {
    pub track: u64,
    pub revision: u64,
    pub epoch: u64,
    pub fingerprint: [u8; 32],
}

impl ScannedInsertVm {
    fn button(self, row: usize) -> WidgetId {
        let id = ID_SETTINGS_PLUGIN_INSERT
            .child(row as u64)
            .child(self.track)
            .child(self.revision)
            .child(self.epoch);
        self.fingerprint
            .into_iter()
            .fold(id, |id, b| id.child(u64::from(b)))
    }
}

impl ClapPluginEntryVm {
    fn action(&self) -> ClapRowAction {
        match &self.status {
            ClapPluginStatusVm::Verified if self.slot_id.is_none() => self
                .insert
                .filter(|ticket| ticket.track != 0)
                .map_or(ClapRowAction::None, ClapRowAction::Insert),
            ClapPluginStatusVm::Crashed { slot_id, .. }
            | ClapPluginStatusVm::Bypassed { slot_id, .. }
                if !self.is_vst3 && self.slot_id == Some(*slot_id) =>
            {
                ClapRowAction::ReloadWorker(*slot_id)
            }
            ClapPluginStatusVm::Quarantined { .. } => {
                ClapRowAction::Unquarantine(self.path.clone())
            }
            _ => ClapRowAction::None,
        }
    }

    fn status_label(&self, pal: &Palette) -> (Color, String) {
        let recovery = |issue: &str| {
            if self.reconnect_from_saved {
                format!("{issue} · 选中此轨，扫描后在上方重新连接")
            } else {
                format!("{issue} · 临时 VST3 无法直接重载")
            }
        };
        match &self.status {
            ClapPluginStatusVm::Verified => (pal.run, "已列入清单 · 未加载".to_owned()),
            ClapPluginStatusVm::Ready { generation, .. } => {
                (pal.run, format!("已加载 · 第 {generation} 代"))
            }
            ClapPluginStatusVm::Bypassed { .. } if self.is_vst3 => {
                (pal.playhead, recovery("已旁通"))
            }
            ClapPluginStatusVm::Crashed { .. } if self.is_vst3 => {
                (pal.record, recovery("运行异常"))
            }
            ClapPluginStatusVm::Bypassed { generation, .. } => {
                (pal.playhead, format!("已旁通 · 第 {generation} 代"))
            }
            ClapPluginStatusVm::Crashed { detail, .. } => {
                (pal.record, format!("运行异常 · {detail}"))
            }
            ClapPluginStatusVm::Quarantined { reason } => {
                (pal.record, format!("已隔离 · {reason}"))
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrashRecoveryPromptVm {
    pub open: bool,
    pub project_title: String,
    pub project_path: String,
    pub revision: u64,
    pub timestamp_label: String,
    pub checkpoint_file: String,
    pub corrupted_reason: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClapCrashBannerVm {
    pub visible: bool,
    pub slot_id: u64,
    pub device_id: Option<u64>,
    pub plugin_name: String,
    pub generation: u64,
    pub fault_summary: String,
    pub auto_bypassed: bool,
    pub details_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InsertConflictVm {
    pub live_track: u64,
    pub live_slot: u64,
    pub epoch: u64,
    pub revision: u64,
    pub live_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectedInsertVm {
    pub track: u64,
    pub slot_id: u64,
    pub track_name: String,
    pub plugin_name: String,
    pub saved: bool,
    pub connected: bool,
    pub can_snapshot: bool,
    pub busy: bool,
    pub conflict: Option<InsertConflictVm>,
}

impl SelectedInsertVm {
    fn disabled(&self) -> bool {
        self.busy
            || self.track == 0
            || self.conflict.as_ref().is_some_and(|c| {
                !self.saved || self.connected || self.can_snapshot || c.live_track == 0
            })
    }

    fn controls(&self, confirming: bool) -> [Option<WidgetId>; 2] {
        if let Some(c) = &self.conflict {
            let ids = if confirming {
                [
                    Some(ID_SETTINGS_INSERT_CANCEL),
                    Some(ID_SETTINGS_INSERT_CONFIRM),
                ]
            } else {
                [Some(ID_SETTINGS_INSERT_RELEASE), None]
            };
            return ids.map(|id| {
                id.map(|key| {
                    key.child(self.track)
                        .child(self.slot_id)
                        .child(c.live_track)
                        .child(c.live_slot)
                        .child(c.epoch)
                        .child(c.revision)
                })
            });
        }
        let primary = if self.connected && self.can_snapshot {
            Some(ID_SETTINGS_INSERT_SNAPSHOT)
        } else if !self.connected && self.saved {
            Some(ID_SETTINGS_INSERT_RESTORE)
        } else {
            None
        };
        [primary, self.saved.then_some(ID_SETTINGS_INSERT_FORGET)]
            .map(|id| id.map(|id| id.child(self.track).child(self.slot_id)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputStateVm {
    #[default]
    Offline,
    Starting,
    Running,
    Muted,
    Rebuilding,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CurrentOutputVm {
    pub state: OutputStateVm,
    pub sample_rate: Option<u32>,
    pub buffer_frames: Option<u32>,
}

impl CurrentOutputVm {
    fn has_device(self) -> bool {
        self.state == OutputStateVm::Running
            && self.sample_rate.is_some_and(|rate| rate != 0)
            && self.buffer_frames.is_some_and(|frames| frames != 0)
    }

    fn label(self) -> &'static str {
        match self.state {
            OutputStateVm::Offline => "未连接",
            OutputStateVm::Starting => "正在启动",
            OutputStateVm::Running if self.has_device() => "已连接",
            OutputStateVm::Running => "等待参数",
            OutputStateVm::Muted => "静音运行",
            OutputStateVm::Rebuilding => "重新连接中",
            OutputStateVm::Failed => "输出出错",
        }
    }

    fn rate_label(self) -> String {
        match self.sample_rate {
            Some(rate) if rate > 0 && rate % 1_000 == 0 => format!("{} kHz", rate / 1_000),
            Some(rate) if rate > 0 && rate % 100 == 0 => {
                format!("{:.1} kHz", rate as f32 / 1000.0)
            }
            Some(rate) if rate > 0 => format!("{rate} Hz"),
            _ => "—".into(),
        }
    }

    fn buffer_label(self, latency_ms: f32) -> String {
        match self.buffer_frames {
            Some(frames) if frames > 0 && latency_ms.is_finite() && latency_ms > 0. => {
                format!("{frames} · {latency_ms:.2} ms")
            }
            Some(frames) if frames > 0 => format!("{frames} 帧"),
            _ => "—".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsDialogVm {
    // General
    pub autosave_enabled: bool,
    pub autosave_interval_secs: u32,
    pub auto_recovery_enabled: bool,
    pub welcome_on_startup: bool,
    pub default_clip_fades: bool,
    pub default_fade_ms: f32,
    // Audio
    pub output: CurrentOutputVm,
    pub driver_name: String,
    pub available_drivers: Vec<String>,
    pub output_device: String,
    pub available_output_devices: Vec<String>,
    pub sample_rate: u32,
    pub buffer_size: u32,
    pub latency_ms: f32,
    pub metronome_volume_db: f32,
    pub metronome_muted: bool,
    pub metronome_routing: String,
    pub count_in_bars: u8,
    pub dag_workers: usize,
    // Shortcuts
    pub shortcuts: Arc<[ShortcutEntryVm]>,
    // Theme
    pub active_theme: ThemeId,
    pub control_craft: Option<ControlCraft>,
    pub custom_theme_id: Option<String>,
    pub custom_theme_name: Option<String>,
    pub ambient_mode: AmbientMode,
    pub reduced_motion: bool,
    pub reduce_transparency: bool,
    // Extensions / CLAP
    pub clap_search_paths: Vec<String>,
    pub include_default_clap_paths: bool,
    pub clap_scan_summary: Option<String>,
    pub insert_target_name: Option<String>,
    pub scan_pending: bool,
    pub plugin_job_pending: bool,
    pub clap_plugins: Vec<ClapPluginEntryVm>,
    pub selected_insert: Option<SelectedInsertVm>,
}

impl SettingsDialogVm {
    pub fn set_output_preferences(&mut self, driver: &str, device: &str, rate: u32, frames: u32) {
        self.driver_name.clear();
        self.driver_name.push_str(driver);
        self.output_device.clear();
        self.output_device.push_str(device);
        self.sample_rate = rate;
        self.buffer_size = frames;
    }

    pub(super) fn plugin_controls_busy(&self) -> bool {
        self.scan_pending || self.plugin_job_pending
    }
}

impl Default for SettingsDialogVm {
    fn default() -> Self {
        Self {
            autosave_enabled: true,
            autosave_interval_secs: 60,
            auto_recovery_enabled: true,
            welcome_on_startup: true,
            default_clip_fades: true,
            default_fade_ms: 2.0,
            output: CurrentOutputVm::default(),
            driver_name: "WASAPI".to_owned(),
            available_drivers: vec!["WASAPI".to_owned(), "ASIO".to_owned(), "Null".to_owned()],
            output_device: "System Default Output".to_owned(),
            available_output_devices: vec!["System Default Output".to_owned()],
            sample_rate: 48_000,
            buffer_size: 256,
            latency_ms: 256.0 / 48.0,
            metronome_volume_db: -6.0,
            metronome_muted: false,
            metronome_routing: "Master".to_owned(),
            count_in_bars: 1,
            dag_workers: 4,
            shortcuts: Arc::default(),
            active_theme: ThemeId::Day,
            control_craft: None,
            custom_theme_id: None,
            custom_theme_name: None,
            ambient_mode: AmbientMode::Calm,
            reduced_motion: false,
            reduce_transparency: false,
            clap_search_paths: Vec::new(),
            include_default_clap_paths: true,
            clap_scan_summary: None,
            insert_target_name: None,
            scan_pending: false,
            plugin_job_pending: false,
            clap_plugins: Vec::new(),
            selected_insert: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsUiAction {
    CloseModal,
    SelectTab(SettingsTab),
    ToggleAutosave(bool),
    CycleAutosaveInterval,
    ToggleAutoRecovery(bool),
    ToggleWelcomeOnStartup(bool),
    ToggleDefaultClipFades(bool),
    CycleAudioDriver,
    CycleOutputDevice,
    SetSampleRate(u32),
    SetBufferSize(u32),
    AdjustMetronomeVolumeDb(f32),
    ToggleMetronomeMute,
    CycleMetronomeRouting,
    CycleCountInBars,
    CycleDagWorkers,
    SelectShortcutScope(usize),
    ClearShortcutSearch,
    BeginShortcutCapture(String),
    ResetShortcut(String),
    ResetAllShortcuts,
    SetTheme(ThemeId),
    ApplyCuratedTheme(CuratedThemeKind),
    SetControlCraft(Option<ControlCraft>),
    SetBackdropPreset(BackdropPresetKind),
    PickCustomBackdropImage,
    ImportCustomTheme,
    CreateThemeFromCurrent,
    CycleAmbientMode,
    ToggleReducedMotion,
    ToggleReduceTransparency,
    ToggleDefaultClapPaths,
    RemoveClapSearchPath(usize),
    AddPluginSearchPath,
    RemovePluginSearchPath { index: usize, path: String },
    RescanClapPlugins,
    SnapshotExternalInsert { track: u64, slot_id: u64 },
    RestoreSavedInsert { track: u64, slot_id: u64 },
    ForgetSavedInsert { track: u64, slot_id: u64 },
    ReleaseInsertConflict(u64, u64, InsertConflictVm),
    InsertScannedPlugin(ScannedInsertVm),
    ReloadClapWorker(u64),
    UnquarantineClapPlugin(String),
    RecoverLastSession,
    DiscardRecovery,
    CrashBannerReload(u64),
    CrashBannerBypass(u64),
    CrashBannerToggleDetails,
    CrashBannerDismiss,
}

#[derive(Clone, Debug)]
pub struct SettingsNavGroupLayout {
    pub heading: &'static str,
    pub heading_rect: Rect,
    pub items: Vec<(usize, SettingsTab, Rect)>,
}

#[derive(Clone, Debug)]
pub struct SelectedInsertLayout {
    rect: Rect,
    info_width: f32,
    buttons: [Option<(WidgetId, Rect)>; 2],
    disabled: bool,
    confirming: bool,
}

impl SelectedInsertLayout {
    pub(super) fn has_button(&self, id: WidgetId) -> bool {
        self.buttons.iter().flatten().any(|(key, _)| *key == id)
    }

    fn new(body: Rect, selected: &SelectedInsertVm, confirming: bool) -> Self {
        let ids = selected.controls(confirming);
        let conflict = selected.conflict.is_some();
        let count = if conflict {
            2.0
        } else {
            ids.iter().flatten().count() as f32
        };
        let width = 110.0_f32.min((body.width - 32.0) * 0.5);
        let occupied = count * (width + 8.0);
        let stacked = body.width - occupied < 276.0 && count > 0.0;
        let rect = Rect::new(
            body.x,
            body.y,
            body.width,
            (if stacked { 86.0 } else { 56.0 }) + if conflict { 20.0 } else { 0.0 },
        );
        let info_width = rect.width - 24.0 - if stacked { 0.0 } else { occupied };
        let mut x = rect.right() - 4.0 - occupied;
        let y = if stacked {
            rect.bottom() - 36.0
        } else {
            rect.center().y - 13.0
        };
        let buttons = ids.map(|id| {
            let result = (id?, Rect::new(x, y, width, 26.0));
            x += width + 8.0;
            Some(result)
        });
        Self {
            rect,
            info_width,
            buttons,
            disabled: selected.disabled(),
            confirming,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SettingsModalLayout {
    pub win: Rect,
    pub rect: Rect,
    pub header: Rect,
    pub close_btn: Rect,
    pub nav_rail: Rect,
    pub nav_groups: Vec<SettingsNavGroupLayout>,
    pub tab_rects: [Rect; 5],
    pub body: Rect,
    pub footer: Rect,
    pub done_btn: Rect,
    // General
    pub autosave_toggle: Option<Rect>,
    pub autosave_interval: Option<Rect>,
    pub recovery_toggle: Option<Rect>,
    pub welcome_toggle: Option<Rect>,
    pub clip_fades_toggle: Option<Rect>,
    // Audio
    pub driver_chip: Option<Rect>,
    pub device_chip: Option<Rect>,
    pub sr_buttons: Vec<(u32, Rect)>,
    pub buf_buttons: Vec<(u32, Rect)>,
    pub met_vol_down: Option<Rect>,
    pub met_vol_up: Option<Rect>,
    pub met_mute: Option<Rect>,
    pub met_routing: Option<Rect>,
    pub count_in: Option<Rect>,
    pub dag_workers: Option<Rect>,
    // Shortcuts
    pub shortcut_search: Option<Rect>,
    pub shortcut_search_clear: Option<Rect>,
    pub shortcut_scopes: Vec<(usize, Rect)>,
    pub shortcut_rows: Vec<ShortcutRowLayout>,
    pub shortcut_reset_all: Option<Rect>,
    // Theme
    pub theme_cards: Vec<(ThemeCardKind, Rect)>,
    pub craft_buttons: Vec<(Option<ControlCraft>, Rect)>,
    pub backdrop_presets: Vec<(BackdropPresetKind, Rect)>,
    pub backdrop_image_btn: Option<Rect>,
    pub theme_import_btn: Option<Rect>,
    pub theme_create_btn: Option<Rect>,
    pub ambient_chip: Option<Rect>,
    pub reduced_motion_toggle: Option<Rect>,
    pub reduce_transparency_toggle: Option<Rect>,
    // Extensions / CLAP
    pub clap_default_paths_toggle: Option<Rect>,
    pub clap_remove_paths: Vec<(usize, Rect)>,
    pub add_plugin_folder: Option<Rect>,
    folder: Option<PluginFolder>,
    pub clap_rescan_btn: Option<Rect>,
    pub scan_pending: bool,
    pub clap_rows: Vec<ClapRowLayout>,
    plugin_pages: Option<PluginPages>,
    pub selected_insert: Option<SelectedInsertLayout>,
}

#[derive(Clone, Debug)]
pub struct ShortcutRowLayout {
    pub index: usize,
    pub action_id: String,
    pub row_rect: Rect,
    pub rebind_rect: Rect,
    pub reset_rect: Option<Rect>,
}

#[derive(Clone, Debug)]
struct PluginFolder {
    index: usize,
    count: usize,
    path: String,
    rect: Rect,
    remove_id: WidgetId,
}

impl PluginFolder {
    fn new(paths: &[String], index: usize, rect: Rect) -> Option<Self> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let index = index.min(paths.len().saturating_sub(1));
        let path = paths.get(index)?;
        let mut signature = DefaultHasher::new();
        path.hash(&mut signature);
        let remove_id = ID_SETTINGS_CLAP_REMOVE_PATH_BASE
            .child(index as u64)
            .child(signature.finish());
        Some(Self {
            index,
            count: paths.len(),
            path: path.clone(),
            rect,
            remove_id,
        })
    }

    fn remove(&self) -> Rect {
        Rect::new(self.rect.right() - 60., self.rect.y + 4., 52., 24.)
    }

    fn controls(&self, scanning: bool) -> [(WidgetId, Rect, &'static str, bool); 3] {
        let remove = self.remove();
        let w = (self.rect.width * 0.2).clamp(40., 60.);
        let next = Rect::new(remove.x - w - 5., remove.y, w, remove.height);
        let prev = Rect::new(next.x - w - 5., remove.y, w, remove.height);
        [
            (
                ID_SETTINGS_PREV_FOLDER,
                prev,
                if w < 50. { "上个" } else { "上一个" },
                self.index > 0,
            ),
            (
                ID_SETTINGS_NEXT_FOLDER,
                next,
                if w < 50. { "下个" } else { "下一个" },
                self.index + 1 < self.count,
            ),
            (self.remove_id, remove, "移除", !scanning),
        ]
    }
}

impl SettingsModalLayout {
    pub(super) fn is_plugin_folder_control(&self, id: WidgetId) -> bool {
        matches!(
            id,
            ID_SETTINGS_ADD_FOLDER
                | ID_SETTINGS_CLAP_DEFAULT_PATHS
                | ID_SETTINGS_CLAP_RESCAN
                | ID_SETTINGS_PREV_FOLDER
                | ID_SETTINGS_NEXT_FOLDER
        ) || self.folder.as_ref().is_some_and(|row| id == row.remove_id)
    }
}

#[derive(Clone, Debug)]
struct PluginPages {
    previous: Rect,
    next: Rect,
    page: usize,
    total: usize,
}

impl PluginPages {
    fn controls(&self) -> [(WidgetId, Rect, &'static str, bool); 2] {
        [
            (
                ID_SETTINGS_PLUGIN_PREVIOUS,
                self.previous,
                "上一页",
                self.page > 0,
            ),
            (
                ID_SETTINGS_PLUGIN_NEXT,
                self.next,
                "下一页",
                self.page + 1 < self.total,
            ),
        ]
    }
}

impl ClapRowLayout {
    pub(super) fn is_insert(&self, id: WidgetId) -> bool {
        matches!(self.action_kind, ClapRowAction::Insert(ticket) if ticket.button(self.index) == id)
    }
}

#[derive(Clone, Debug)]
pub struct ClapRowLayout {
    pub index: usize,
    pub row_rect: Rect,
    pub action_rect: Option<Rect>,
    pub action_kind: ClapRowAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClapRowAction {
    Insert(ScannedInsertVm),
    None,
    ReloadWorker(u64),
    Unquarantine(String),
}

#[derive(Clone, Copy, Debug)]
pub struct CrashRecoveryModalLayout {
    pub win: Rect,
    pub rect: Rect,
    pub header: Rect,
    pub body: Rect,
    pub recover_btn: Option<Rect>,
    pub discard_btn: Rect,
}

#[derive(Clone, Copy, Debug)]
pub struct ClapCrashBannerLayout {
    pub rect: Rect,
    pub reload_btn: Rect,
    pub bypass_btn: Rect,
    pub details_btn: Rect,
    pub dismiss_btn: Rect,
    pub details_rect: Option<Rect>,
}

/// Filters shortcuts by `state.shortcut_scope` and case-insensitive `state.shortcut_query`.
pub fn filtered_shortcuts<'a>(
    vm: &'a SettingsDialogVm,
    state: &SettingsModalState,
) -> Vec<&'a ShortcutEntryVm> {
    let scope_filter = SHORTCUT_SCOPES
        .get(state.shortcut_scope)
        .copied()
        .filter(|&s| s != "All");
    let query = state.shortcut_query.trim().to_ascii_lowercase();
    vm.shortcuts
        .iter()
        .filter(|row| scope_filter.is_none_or(|wanted| row.scope.eq_ignore_ascii_case(wanted)))
        .filter(|row| {
            if query.is_empty() {
                return true;
            }
            shortcut_labels::action(&row.action_id, &row.label)
                .to_ascii_lowercase()
                .contains(&query)
                || shortcut_labels::scope(&row.scope)
                    .to_ascii_lowercase()
                    .contains(&query)
                || row.scope.to_ascii_lowercase().contains(&query)
                || row.label.to_ascii_lowercase().contains(&query)
                || row.group.to_ascii_lowercase().contains(&query)
                || row.action_id.to_ascii_lowercase().contains(&query)
                || row.binding.to_ascii_lowercase().contains(&query)
        })
        .collect()
}

pub const CRAFT_OPTIONS: [(Option<ControlCraft>, &str); 5] = [
    (None, "自动"),
    (Some(ControlCraft::Glaze), "釉面"),
    (Some(ControlCraft::Letterpress), "压印"),
    (Some(ControlCraft::Frost), "磨砂"),
    (Some(ControlCraft::Anodized), "阳极氧化"),
];

/// Computes non-overlapping, clamped layout for the Settings modal on `ZLayer::Modal`.
pub fn layout_settings_modal(
    win: Rect,
    state: &SettingsModalState,
    vm: &SettingsDialogVm,
) -> SettingsModalLayout {
    let w = (win.width - 48.0)
        .clamp(480.0, 1320.0)
        .min(win.width.max(320.0));
    let h = (win.height - 48.0)
        .clamp(360.0, 840.0)
        .min(win.height.max(240.0));
    let rect = Rect::new(win.center().x - w * 0.5, win.center().y - h * 0.5, w, h);
    let pad = 16.0;
    let header = Rect::new(rect.x + pad, rect.y + 10.0, rect.width - pad * 2.0, 32.0);
    let close_btn = Rect::new(header.right() - 24.0, header.center().y - 12.0, 24.0, 24.0);
    let footer = Rect::new(
        rect.x + pad,
        rect.bottom() - 42.0,
        rect.width - pad * 2.0,
        30.0,
    );
    let done_btn = Rect::new(footer.right() - 88.0, footer.center().y - 13.0, 88.0, 26.0);

    let split_top = header.bottom() + 14.0;
    let split_h = (footer.y - split_top - 10.0).max(80.0);
    let nav_w = 216.0_f32.min((rect.width - pad * 3.0) * 0.28).max(148.0);
    let nav_rail = Rect::new(rect.x + pad, split_top, nav_w, split_h);

    let mut tab_rects = [Rect::ZERO; 5];
    let mut nav_groups = Vec::with_capacity(3);
    let nav_pad = 10.0;
    let item_w = (nav_rail.width - nav_pad * 2.0).max(80.0);
    let mut ny = nav_rail.y + 12.0;

    let group_specs: [(&str, &[(usize, SettingsTab)]); 3] = [
        (
            "工作区",
            &[
                (0, SettingsTab::General),
                (1, SettingsTab::Audio),
                (2, SettingsTab::Shortcuts),
            ],
        ),
        ("外观", &[(3, SettingsTab::Theme)]),
        ("插件", &[(4, SettingsTab::Extensions)]),
    ];

    for (g_idx, (heading, tabs)) in group_specs.iter().enumerate() {
        if g_idx > 0 {
            ny += 10.0;
        }
        let heading_rect = Rect::new(
            nav_rail.x + nav_pad + 4.0,
            ny,
            (item_w - 4.0).max(40.0),
            16.0,
        );
        ny += 18.0;
        let mut items = Vec::with_capacity(tabs.len());
        for &(tab_idx, tab) in *tabs {
            let item_r = Rect::new(nav_rail.x + nav_pad, ny, item_w, 30.0);
            tab_rects[tab_idx] = item_r;
            items.push((tab_idx, tab, item_r));
            ny += 32.0;
        }
        nav_groups.push(SettingsNavGroupLayout {
            heading,
            heading_rect,
            items,
        });
    }

    let body_x = nav_rail.right() + 16.0;
    let body = Rect::new(
        body_x,
        split_top,
        (rect.right() - pad - body_x).max(200.0),
        split_h,
    );

    let mut out = SettingsModalLayout {
        win,
        rect,
        header,
        close_btn,
        nav_rail,
        nav_groups,
        tab_rects,
        body,
        footer,
        done_btn,
        autosave_toggle: None,
        autosave_interval: None,
        recovery_toggle: None,
        welcome_toggle: None,
        clip_fades_toggle: None,
        driver_chip: None,
        device_chip: None,
        sr_buttons: Vec::new(),
        buf_buttons: Vec::new(),
        met_vol_down: None,
        met_vol_up: None,
        met_mute: None,
        met_routing: None,
        count_in: None,
        dag_workers: None,
        shortcut_search: None,
        shortcut_search_clear: None,
        shortcut_scopes: Vec::new(),
        shortcut_rows: Vec::new(),
        shortcut_reset_all: None,
        theme_cards: Vec::new(),
        craft_buttons: Vec::new(),
        backdrop_presets: Vec::new(),
        backdrop_image_btn: None,
        theme_import_btn: None,
        theme_create_btn: None,
        ambient_chip: None,
        reduced_motion_toggle: None,
        reduce_transparency_toggle: None,
        clap_default_paths_toggle: None,
        clap_remove_paths: Vec::new(),
        add_plugin_folder: None,
        folder: None,
        clap_rescan_btn: None,
        scan_pending: vm.plugin_controls_busy(),
        clap_rows: Vec::new(),
        plugin_pages: None,
        selected_insert: None,
    };

    match state.tab {
        SettingsTab::General => {
            let cols = if body.width >= 600.0 { 2usize } else { 1usize };
            let gap = 10.0;
            let col_w = ((body.width - gap * (cols as f32 - 1.0)) / cols as f32).max(200.0);
            let top_h = if cols == 2 { 112.0 } else { 88.0 };
            let bot_h = if cols == 2 { 92.0 } else { 60.0 };

            let c0 = Rect::new(body.x, body.y, col_w, top_h);
            out.autosave_toggle = Some(Rect::new(c0.right() - 50.0, c0.y + 14.0, 38.0, 22.0));
            out.autosave_interval = Some(Rect::new(
                c0.right() - 126.0,
                c0.bottom() - 36.0,
                114.0,
                26.0,
            ));

            let c1 = if cols == 2 {
                Rect::new(body.x + col_w + gap, body.y, col_w, top_h)
            } else {
                Rect::new(body.x, c0.bottom() + gap, col_w, bot_h)
            };
            out.recovery_toggle = Some(Rect::new(c1.right() - 50.0, c1.y + 14.0, 38.0, 22.0));

            let row2_y = if cols == 2 {
                c0.bottom() + gap
            } else {
                c1.bottom() + gap
            };
            let c2 = Rect::new(body.x, row2_y, col_w, bot_h);
            out.welcome_toggle = Some(Rect::new(c2.right() - 50.0, c2.y + 14.0, 38.0, 22.0));

            let c3 = if cols == 2 {
                Rect::new(body.x + col_w + gap, row2_y, col_w, bot_h)
            } else {
                Rect::new(body.x, c2.bottom() + gap, col_w, bot_h)
            };
            if c3.bottom() <= body.bottom() + 2.0 {
                out.clip_fades_toggle = Some(Rect::new(c3.right() - 50.0, c3.y + 14.0, 38.0, 22.0));
            }
        }
        SettingsTab::Audio => {
            let compact_h = body.height < 460.0;
            let two_col = body.width >= 660.0;
            let gap = if compact_h { 7.0 } else { 10.0 };
            let hero_h = if compact_h { 52.0 } else { 62.0 };
            let mut y = body.y + hero_h + gap;

            if two_col {
                let col_w = ((body.width - gap) * 0.5).floor();
                let r_col_x = body.x + col_w + gap;
                let r_col_w = (body.width - col_w - gap).max(160.0);

                let row1_h = if compact_h { 64.0 } else { 72.0 };
                out.driver_chip = Some(Rect::new(
                    body.x + 12.0,
                    y + row1_h - 34.0,
                    (col_w - 24.0).max(120.0),
                    26.0,
                ));
                out.device_chip = Some(Rect::new(
                    r_col_x + 12.0,
                    y + row1_h - 34.0,
                    (r_col_w - 24.0).max(120.0),
                    26.0,
                ));
                y += row1_h + gap;

                let row2_h = if compact_h { 68.0 } else { 76.0 };
                let sr_count = SETTINGS_SAMPLE_RATES.len() as f32;
                let sr_inner_w = (col_w - 24.0).max(150.0);
                let sr_btn_w = ((sr_inner_w - (sr_count - 1.0) * 6.0) / sr_count).max(46.0);
                let mut sx = body.x + 12.0;
                for &sr in SETTINGS_SAMPLE_RATES {
                    out.sr_buttons
                        .push((sr, Rect::new(sx, y + row2_h - 34.0, sr_btn_w, 26.0)));
                    sx += sr_btn_w + 6.0;
                }

                let buf_count = SETTINGS_BUFFER_SIZES.len() as f32;
                let buf_inner_w = (r_col_w - 24.0).max(200.0);
                let buf_btn_w = ((buf_inner_w - (buf_count - 1.0) * 5.0) / buf_count).max(38.0);
                let mut bx = r_col_x + 12.0;
                for &buf in SETTINGS_BUFFER_SIZES {
                    out.buf_buttons
                        .push((buf, Rect::new(bx, y + row2_h - 34.0, buf_btn_w, 26.0)));
                    bx += buf_btn_w + 5.0;
                }
                y += row2_h + gap;

                let row3_h = if compact_h { 70.0 } else { 78.0 };
                if y + row3_h <= body.bottom() + 2.0 {
                    let ctrl_y = y + row3_h - 34.0;
                    let step_w = 26.0;
                    let mute_w = 62.0;
                    out.met_vol_down = Some(Rect::new(body.x + 12.0, ctrl_y, step_w, 26.0));
                    out.met_mute = Some(Rect::new(
                        body.x + col_w - 12.0 - mute_w,
                        ctrl_y,
                        mute_w,
                        26.0,
                    ));
                    out.met_vol_up = Some(Rect::new(
                        body.x + col_w - 12.0 - mute_w - 8.0 - step_w,
                        ctrl_y,
                        step_w,
                        26.0,
                    ));

                    let half_ctrl = ((r_col_w - 32.0) * 0.5).clamp(96.0, 160.0);
                    out.met_routing = Some(Rect::new(r_col_x + 12.0, ctrl_y, half_ctrl, 26.0));
                    out.count_in = Some(Rect::new(
                        r_col_x + r_col_w - 12.0 - half_ctrl,
                        ctrl_y,
                        half_ctrl,
                        26.0,
                    ));
                    y += row3_h + gap;
                }

                let row4_h = if compact_h { 48.0 } else { 58.0 };
                if y + row4_h <= body.bottom() + 2.0 {
                    out.dag_workers = Some(Rect::new(
                        body.right() - 120.0,
                        y + (row4_h - 26.0) * 0.5,
                        108.0,
                        26.0,
                    ));
                }
            } else {
                let row_h = 38.0;
                let right_w = 220.0_f32.min(body.width * 0.48);
                out.driver_chip = Some(Rect::new(
                    body.right() - right_w - 10.0,
                    y + 6.0,
                    right_w,
                    26.0,
                ));
                y += row_h + 6.0;
                out.device_chip = Some(Rect::new(
                    body.right() - right_w - 10.0,
                    y + 6.0,
                    right_w,
                    26.0,
                ));
                y += row_h + 6.0;

                let sr_count = SETTINGS_SAMPLE_RATES.len() as f32;
                let sr_btn_w = ((right_w - (sr_count - 1.0) * 6.0) / sr_count).max(54.0);
                let sr_total_w = sr_btn_w * sr_count + (sr_count - 1.0) * 6.0;
                let mut sx = body.right() - 10.0 - sr_total_w;
                for &sr in SETTINGS_SAMPLE_RATES {
                    out.sr_buttons
                        .push((sr, Rect::new(sx, y + 6.0, sr_btn_w, 26.0)));
                    sx += sr_btn_w + 6.0;
                }
                y += row_h + 6.0;

                let buf_count = SETTINGS_BUFFER_SIZES.len() as f32;
                let buf_btn_w =
                    ((right_w.max(250.0) - (buf_count - 1.0) * 5.0) / buf_count).max(42.0);
                let buf_total_w = buf_btn_w * buf_count + (buf_count - 1.0) * 5.0;
                let mut bx = body.right() - 10.0 - buf_total_w;
                for &buf in SETTINGS_BUFFER_SIZES {
                    out.buf_buttons
                        .push((buf, Rect::new(bx, y + 6.0, buf_btn_w, 26.0)));
                    bx += buf_btn_w + 5.0;
                }
                y += row_h + 6.0;

                let mute_w = 56.0;
                let step_w = 24.0;
                let rx = body.right() - 10.0;
                out.met_mute = Some(Rect::new(rx - mute_w, y + 6.0, mute_w, 26.0));
                out.met_vol_up = Some(Rect::new(rx - mute_w - 6.0 - step_w, y + 6.0, step_w, 26.0));
                out.met_vol_down = Some(Rect::new(
                    rx - mute_w - 6.0 - step_w - 64.0 - step_w,
                    y + 6.0,
                    step_w,
                    26.0,
                ));
                y += row_h + 6.0;

                if y + row_h <= body.bottom() + 2.0 {
                    let half_ctrl = 108.0;
                    out.count_in = Some(Rect::new(rx - half_ctrl, y + 6.0, half_ctrl, 26.0));
                    out.met_routing = Some(Rect::new(
                        rx - half_ctrl * 2.0 - 8.0,
                        y + 6.0,
                        half_ctrl,
                        26.0,
                    ));
                    y += row_h + 6.0;
                }
                if y + row_h <= body.bottom() + 2.0 {
                    out.dag_workers = Some(Rect::new(rx - 96.0, y + 6.0, 96.0, 26.0));
                }
            }
        }
        SettingsTab::Shortcuts => {
            let search_r = Rect::new(body.x, body.y, (body.width - 110.0).max(160.0), 28.0);
            out.shortcut_search = Some(search_r);
            if !state.shortcut_query.is_empty() {
                out.shortcut_search_clear = Some(Rect::new(
                    search_r.right() - 22.0,
                    search_r.center().y - 7.0,
                    14.0,
                    14.0,
                ));
            }
            out.shortcut_reset_all =
                Some(Rect::new(body.right() - 100.0, body.y + 1.0, 100.0, 26.0));

            let scope_y = search_r.bottom() + 8.0;
            let scope_gap = 5.0;
            let scope_w = ((body.width - scope_gap * (SHORTCUT_SCOPES.len() as f32 - 1.0))
                / SHORTCUT_SCOPES.len() as f32)
                .clamp(52.0, 96.0);
            let mut sx = body.x;
            for (idx, _) in SHORTCUT_SCOPES.iter().enumerate() {
                if sx + scope_w <= body.right() + 1.0 {
                    out.shortcut_scopes
                        .push((idx, Rect::new(sx, scope_y, scope_w, 22.0)));
                }
                sx += scope_w + scope_gap;
            }

            let list_top = scope_y + 30.0;
            let cols = if body.width >= 760.0 { 2usize } else { 1usize };
            let col_gap = 8.0;
            let row_h = if cols == 2 { 44.0 } else { 34.0 };
            let row_gap = 6.0;
            let stride_y = row_h + row_gap;
            let max_vis_rows = ((body.bottom() - list_top + row_gap) / stride_y)
                .floor()
                .max(0.0) as usize;
            let max_items = max_vis_rows * cols;
            let filtered = filtered_shortcuts(vm, state);
            let scroll_skip = ((state.scroll_y.max(0.0) / stride_y).floor() as usize) * cols;
            let start = scroll_skip.min(filtered.len().saturating_sub(max_items));
            let card_w = ((body.width - col_gap * (cols as f32 - 1.0)) / cols as f32).max(200.0);
            for (vis_idx, row) in filtered.iter().skip(start).take(max_items).enumerate() {
                let col = vis_idx % cols;
                let r_idx = vis_idx / cols;
                let cx = body.x + col as f32 * (card_w + col_gap);
                let cy = list_top + r_idx as f32 * stride_y;
                let row_rect = Rect::new(cx, cy, card_w, row_h);
                let reset_rect = row.customized.then(|| {
                    Rect::new(
                        row_rect.right() - 52.0,
                        row_rect.center().y - 11.0,
                        46.0,
                        22.0,
                    )
                });
                let rebind_w = if cols == 2 { 94.0 } else { 118.0 };
                let rebind_right = reset_rect.map_or(row_rect.right() - 8.0, |r| r.x - 6.0);
                let rebind_rect = Rect::new(
                    rebind_right - rebind_w,
                    row_rect.center().y - 11.0,
                    rebind_w,
                    22.0,
                );
                out.shortcut_rows.push(ShortcutRowLayout {
                    index: start + vis_idx,
                    action_id: row.action_id.clone(),
                    row_rect,
                    rebind_rect,
                    reset_rect,
                });
            }
        }
        SettingsTab::Theme => {
            let mut card_kinds: Vec<ThemeCardKind> = ThemeId::ALL
                .into_iter()
                .map(ThemeCardKind::BuiltIn)
                .collect();
            for curated in CuratedThemeKind::ALL {
                card_kinds.push(ThemeCardKind::Curated(curated));
            }
            if let Some(name) = vm.custom_theme_name.as_deref() {
                let is_curated = vm
                    .custom_theme_id
                    .as_deref()
                    .and_then(CuratedThemeKind::from_id)
                    .is_some();
                if !is_curated && !name.trim().is_empty() {
                    card_kinds.push(ThemeCardKind::CustomActive(name.to_owned()));
                }
            }

            let compact_w = body.width < 760.0;
            let compact_h = body.height < 520.0 || (compact_w && body.height < 560.0);
            let cols = if body.width >= 760.0 { 4usize } else { 3usize };
            let rows = card_kinds.len().div_ceil(cols).max(1);
            let gap_x = 10.0;
            let gap_y = if compact_h { 6.0 } else { 10.0 };
            let header_h = if compact_h { 22.0 } else { 26.0 };
            let grid_top = body.y + header_h;
            let grid_to_deck_gap = if compact_h { 8.0 } else { 12.0 };
            let deck_heading_h = if compact_h { 18.0 } else { 22.0 };
            let craft_h = if compact_h { 34.0 } else { 52.0 };
            let row_h = if compact_h { 34.0 } else { 48.0 };
            let row_gap = if compact_h { 5.0 } else { 8.0 };
            let extra_rows = if compact_w { 3.0 } else { 2.0 };
            let deck_h = deck_heading_h
                + craft_h
                + row_gap
                + extra_rows * row_h
                + (extra_rows - 1.0) * row_gap;
            let grid_avail_h =
                (body.bottom() - deck_h - grid_to_deck_gap - grid_top).max(rows as f32 * 48.0);
            let card_w = ((body.width - gap_x * (cols as f32 - 1.0)) / cols as f32).max(120.0);
            let card_h =
                ((grid_avail_h - gap_y * (rows as f32 - 1.0)) / rows as f32).clamp(48.0, 152.0);

            for (i, kind) in card_kinds.into_iter().enumerate() {
                let col = i % cols;
                let row = i / cols;
                let cx = body.x + col as f32 * (card_w + gap_x);
                let cy = grid_top + row as f32 * (card_h + gap_y);
                out.theme_cards
                    .push((kind, Rect::new(cx, cy, card_w, card_h)));
            }

            let deck_top = grid_top
                + rows as f32 * card_h
                + (rows.saturating_sub(1)) as f32 * gap_y
                + grid_to_deck_gap;
            let mut y = deck_top + deck_heading_h;
            let btn_y_off = (row_h - 26.0) * 0.5;
            let toggle_y_off = (row_h - 22.0) * 0.5;

            if compact_h {
                let craft_widths: [f32; 5] = [56.0, 62.0, 88.0, 60.0, 82.0];
                let craft_gap = 6.0;
                let mut cx = body.right() - 10.0;
                let mut craft_rev = Vec::with_capacity(5);
                for ((craft_opt, _), &cw) in CRAFT_OPTIONS.iter().zip(craft_widths.iter()).rev() {
                    cx -= cw;
                    craft_rev.push((
                        *craft_opt,
                        Rect::new(cx, y + (craft_h - 26.0) * 0.5, cw, 26.0),
                    ));
                    cx -= craft_gap;
                }
                craft_rev.reverse();
                out.craft_buttons = craft_rev;
            } else {
                let craft_gap = 8.0;
                let n = CRAFT_OPTIONS.len() as f32;
                let cw = ((body.width - craft_gap * (n - 1.0)) / n).max(80.0);
                let mut cx = body.x;
                for &(craft_opt, _) in &CRAFT_OPTIONS {
                    out.craft_buttons
                        .push((craft_opt, Rect::new(cx, y, cw, craft_h)));
                    cx += cw + craft_gap;
                }
            }
            y += craft_h + row_gap;

            let img_btn_w = 68.0;
            let preset_widths: [f32; 4] = [46.0, 54.0, 50.0, 46.0];
            let preset_gap = 4.0;
            let create_w = 154.0;
            let import_w = 104.0;

            if compact_w {
                let img_btn_r = Rect::new(
                    body.right() - 10.0 - img_btn_w,
                    y + btn_y_off,
                    img_btn_w,
                    26.0,
                );
                out.backdrop_image_btn = Some(img_btn_r);

                let mut bx = img_btn_r.x - 8.0;
                let mut preset_rev = Vec::with_capacity(4);
                for (&kind, &pw) in BackdropPresetKind::ALL
                    .iter()
                    .zip(preset_widths.iter())
                    .rev()
                {
                    bx -= pw;
                    preset_rev.push((kind, Rect::new(bx, y + btn_y_off, pw, 26.0)));
                    bx -= preset_gap;
                }
                preset_rev.reverse();
                out.backdrop_presets = preset_rev;
                y += row_h + row_gap;

                if y + row_h <= body.bottom() + 2.0 {
                    let create_r = Rect::new(
                        body.right() - 10.0 - create_w,
                        y + btn_y_off,
                        create_w,
                        26.0,
                    );
                    let import_r =
                        Rect::new(create_r.x - 6.0 - import_w, y + btn_y_off, import_w, 26.0);
                    out.theme_create_btn = Some(create_r);
                    out.theme_import_btn = Some(import_r);
                    y += row_h + row_gap;
                }

                if y + row_h <= body.bottom() + 2.0 {
                    let third_gap = 8.0;
                    let third_w = ((body.width - third_gap * 2.0) / 3.0).floor();
                    let last_w = (body.width - 2.0 * (third_w + third_gap)).max(third_w);
                    let ambient_w = 84.0;
                    out.ambient_chip = Some(Rect::new(
                        body.x + third_w - 8.0 - ambient_w,
                        y + btn_y_off,
                        ambient_w,
                        26.0,
                    ));
                    let rm_x = body.x + third_w + third_gap;
                    out.reduced_motion_toggle = Some(Rect::new(
                        rm_x + third_w - 48.0,
                        y + toggle_y_off,
                        38.0,
                        22.0,
                    ));
                    let rt_x = rm_x + third_w + third_gap;
                    out.reduce_transparency_toggle = Some(Rect::new(
                        rt_x + last_w - 48.0,
                        y + toggle_y_off,
                        38.0,
                        22.0,
                    ));
                }
            } else {
                let split_gap = 10.0;
                let left_w = ((body.width - split_gap) * 0.57).floor();
                let right_x = body.x + left_w + split_gap;
                let right_w = (body.width - left_w - split_gap).max(160.0);

                let img_btn_r = Rect::new(
                    body.x + left_w - 10.0 - img_btn_w,
                    y + btn_y_off,
                    img_btn_w,
                    26.0,
                );
                out.backdrop_image_btn = Some(img_btn_r);

                let mut bx = img_btn_r.x - 8.0;
                let mut preset_rev = Vec::with_capacity(4);
                for (&kind, &pw) in BackdropPresetKind::ALL
                    .iter()
                    .zip(preset_widths.iter())
                    .rev()
                {
                    bx -= pw;
                    preset_rev.push((kind, Rect::new(bx, y + btn_y_off, pw, 26.0)));
                    bx -= preset_gap;
                }
                preset_rev.reverse();
                out.backdrop_presets = preset_rev;

                out.ambient_chip = Some(Rect::new(
                    right_x + right_w - 114.0,
                    y + btn_y_off,
                    104.0,
                    26.0,
                ));
                y += row_h + row_gap;

                if y + row_h <= body.bottom() + 2.0 {
                    let create_r = Rect::new(
                        body.x + left_w - 10.0 - create_w,
                        y + btn_y_off,
                        create_w,
                        26.0,
                    );
                    let import_r =
                        Rect::new(create_r.x - 6.0 - import_w, y + btn_y_off, import_w, 26.0);
                    out.theme_create_btn = Some(create_r);
                    out.theme_import_btn = Some(import_r);

                    let mini_gap = 10.0;
                    let mini_w = ((right_w - mini_gap) * 0.5).floor();
                    out.reduced_motion_toggle = Some(Rect::new(
                        right_x + mini_w - 48.0,
                        y + toggle_y_off,
                        38.0,
                        22.0,
                    ));
                    out.reduce_transparency_toggle = Some(Rect::new(
                        right_x + right_w - 48.0,
                        y + toggle_y_off,
                        38.0,
                        22.0,
                    ));
                }
            }
        }
        SettingsTab::Extensions => {
            let mut y = body.y;
            if let Some(selected) = &vm.selected_insert {
                let row = SelectedInsertLayout::new(
                    body,
                    selected,
                    state.pending_release.as_ref() == Some(selected),
                );
                y = row.rect.bottom() + 10.0;
                out.selected_insert = Some(row);
            }
            let hero_h = 66.0;
            out.clap_default_paths_toggle = Some(Rect::new(body.x + 12.0, y + 36.0, 136.0, 22.0));
            let scan_w = ((body.width - 32.0) * 0.54).min(114.);
            let scan = Rect::new(body.right() - scan_w - 12., y + 7., scan_w, 26.);
            let add_w = (body.width - 32. - scan_w).min(86.);
            out.add_plugin_folder =
                Some(Rect::new(scan.x - add_w - 8., scan.y, add_w, scan.height));
            out.clap_rescan_btn = Some(scan);
            y += hero_h + 10.;
            if let Some(folder) = PluginFolder::new(
                &vm.clap_search_paths,
                state.plugin_folder,
                Rect::new(body.x, y, body.width, 56.),
            ) {
                out.clap_remove_paths.push((folder.index, folder.remove()));
                out.folder = Some(folder);
                y += 64.;
            }

            let cols = if body.width >= 720.0 { 2usize } else { 1usize };
            let col_gap = 10.0;
            let card_h = 54.0;
            let row_gap = 8.0;
            let stride_y = card_h + row_gap;
            let max_rows = ((body.bottom() - y + row_gap) / stride_y).floor().max(0.0) as usize;
            let max_items = max_rows * cols;
            let card_w = ((body.width - col_gap * (cols as f32 - 1.0)) / cols as f32).max(200.0);
            let total = vm.clap_plugins.len().div_ceil(max_items.max(1));
            let page = state.plugin_page.min(total.saturating_sub(1));
            if total > 1 && max_items > 0 {
                let width = (done_btn.x - footer.x - 12.0).min(220.0);
                let next = Rect::new(done_btn.x - 76.0, done_btn.y, 64.0, done_btn.height);
                let previous = Rect::new(next.right() - width, done_btn.y, 64.0, done_btn.height);
                out.plugin_pages = Some(PluginPages {
                    previous,
                    next,
                    page,
                    total,
                });
            }
            let first = page * max_items;
            for (idx, plugin) in vm
                .clap_plugins
                .iter()
                .enumerate()
                .skip(first)
                .take(max_items)
            {
                let col = (idx - first) % cols;
                let r_idx = (idx - first) / cols;
                let cx = body.x + col as f32 * (card_w + col_gap);
                let cy = y + r_idx as f32 * stride_y;
                let row_rect = Rect::new(cx, cy, card_w, card_h);
                let action_kind = match plugin.action() {
                    ClapRowAction::Insert(_) if vm.plugin_controls_busy() => ClapRowAction::None,
                    action => action,
                };
                let btn_w = if action_kind == ClapRowAction::None {
                    0.0
                } else {
                    96.0
                };
                let action_rect = (btn_w > 0.0).then(|| {
                    Rect::new(
                        row_rect.right() - btn_w - 10.0,
                        row_rect.center().y - 12.0,
                        btn_w,
                        24.0,
                    )
                });
                out.clap_rows.push(ClapRowLayout {
                    index: idx,
                    row_rect,
                    action_rect,
                    action_kind,
                });
            }
        }
    }

    out
}

pub fn sync_settings_overlay(overlays: &mut OverlayStack, layout: &SettingsModalLayout) {
    overlays.open(
        OverlayEntry::new(OVL_SETTINGS_MODAL, ZLayer::Modal, layout.rect)
            .dismiss(Dismiss::ESC_ONLY),
    );
}

pub fn register_settings_modal_hits(layout: &SettingsModalLayout, hits: &mut HitStack) {
    let add_btn = |id: WidgetId, r: Rect, hits: &mut HitStack| {
        if !r.is_empty() {
            hits.add(
                HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                    .layer(ZLayer::Modal)
                    .cursor(CursorIcon::Pointer),
            );
        }
    };

    hits.add(HitRegion::new(ID_SETTINGS_BG, layout.win, Sense::CLICK).layer(ZLayer::Modal));
    hits.add(HitRegion::new(ID_SETTINGS_PANEL, layout.rect, Sense::CLICK).layer(ZLayer::Modal));
    add_btn(ID_SETTINGS_CLOSE, layout.close_btn, hits);
    add_btn(ID_SETTINGS_DONE, layout.done_btn, hits);
    for (idx, &tr) in layout.tab_rects.iter().enumerate() {
        add_btn(ID_SETTINGS_TAB_BASE.child(idx as u64), tr, hits);
    }

    if let Some(r) = layout.autosave_toggle {
        add_btn(ID_SETTINGS_AUTOSAVE_TOGGLE, r, hits);
    }
    if let Some(r) = layout.autosave_interval {
        add_btn(ID_SETTINGS_AUTOSAVE_INTERVAL, r, hits);
    }
    if let Some(r) = layout.recovery_toggle {
        add_btn(ID_SETTINGS_RECOVERY_TOGGLE, r, hits);
    }
    if let Some(r) = layout.welcome_toggle {
        add_btn(ID_SETTINGS_WELCOME_TOGGLE, r, hits);
    }
    if let Some(r) = layout.clip_fades_toggle {
        add_btn(ID_SETTINGS_CLIP_FADES_TOGGLE, r, hits);
    }

    if let Some(r) = layout.driver_chip {
        add_btn(ID_SETTINGS_AUDIO_DRIVER, r, hits);
    }
    if let Some(r) = layout.device_chip {
        add_btn(ID_SETTINGS_AUDIO_DEVICE, r, hits);
    }
    for (idx, &(_, r)) in layout.sr_buttons.iter().enumerate() {
        add_btn(ID_SETTINGS_AUDIO_SR_BASE.child(idx as u64), r, hits);
    }
    for (idx, &(_, r)) in layout.buf_buttons.iter().enumerate() {
        add_btn(ID_SETTINGS_AUDIO_BUF_BASE.child(idx as u64), r, hits);
    }
    if let Some(r) = layout.met_vol_down {
        add_btn(ID_SETTINGS_METRONOME_VOL_DOWN, r, hits);
    }
    if let Some(r) = layout.met_vol_up {
        add_btn(ID_SETTINGS_METRONOME_VOL_UP, r, hits);
    }
    if let Some(r) = layout.met_mute {
        add_btn(ID_SETTINGS_METRONOME_MUTE, r, hits);
    }
    if let Some(r) = layout.met_routing {
        add_btn(ID_SETTINGS_METRONOME_ROUTING, r, hits);
    }
    if let Some(r) = layout.count_in {
        add_btn(ID_SETTINGS_COUNT_IN, r, hits);
    }
    if let Some(r) = layout.dag_workers {
        add_btn(ID_SETTINGS_DAG_WORKERS, r, hits);
    }

    if let Some(r) = layout.shortcut_search {
        hits.add(
            HitRegion::new(ID_SETTINGS_SHORTCUT_SEARCH, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Modal)
                .cursor(CursorIcon::Text),
        );
    }
    if let Some(r) = layout.shortcut_search_clear {
        add_btn(ID_SETTINGS_SHORTCUT_SEARCH_CLEAR, r, hits);
    }
    if let Some(r) = layout.shortcut_reset_all {
        add_btn(ID_SETTINGS_SHORTCUT_RESET_ALL, r, hits);
    }
    for &(scope_idx, r) in &layout.shortcut_scopes {
        add_btn(
            ID_SETTINGS_SHORTCUT_SCOPE_BASE.child(scope_idx as u64),
            r,
            hits,
        );
    }
    for row in &layout.shortcut_rows {
        add_btn(
            ID_SETTINGS_SHORTCUT_REBIND_BASE.child(row.index as u64),
            row.rebind_rect,
            hits,
        );
        if let Some(rr) = row.reset_rect {
            add_btn(
                ID_SETTINGS_SHORTCUT_RESET_BASE.child(row.index as u64),
                rr,
                hits,
            );
        }
    }

    for (idx, (_, r)) in layout.theme_cards.iter().enumerate() {
        add_btn(ID_SETTINGS_THEME_CARD_BASE.child(idx as u64), *r, hits);
    }
    for (idx, &(_, r)) in layout.craft_buttons.iter().enumerate() {
        add_btn(ID_SETTINGS_CRAFT_BASE.child(idx as u64), r, hits);
    }
    for (idx, &(_, r)) in layout.backdrop_presets.iter().enumerate() {
        add_btn(ID_SETTINGS_BACKDROP_PRESET_BASE.child(idx as u64), r, hits);
    }
    if let Some(r) = layout.backdrop_image_btn {
        add_btn(ID_SETTINGS_THEME_BACKDROP_IMAGE, r, hits);
    }
    if let Some(r) = layout.theme_import_btn {
        add_btn(ID_SETTINGS_THEME_IMPORT_JSON, r, hits);
    }
    if let Some(r) = layout.theme_create_btn {
        add_btn(ID_SETTINGS_THEME_CREATE_FROM_CURRENT, r, hits);
    }
    if let Some(r) = layout.ambient_chip {
        add_btn(ID_SETTINGS_AMBIENT_MODE, r, hits);
    }
    if let Some(r) = layout.reduced_motion_toggle {
        add_btn(ID_SETTINGS_REDUCED_MOTION, r, hits);
    }
    if let Some(r) = layout.reduce_transparency_toggle {
        add_btn(ID_SETTINGS_REDUCE_TRANSPARENCY, r, hits);
    }

    if let Some(row) = &layout.selected_insert {
        hits.add(
            HitRegion::new(ID_SETTINGS_INSERT_CARD, row.rect, Sense::CLICK).layer(ZLayer::Modal),
        );
        if !row.disabled {
            for &(id, rect) in row.buttons.iter().flatten() {
                add_btn(id, rect, hits);
            }
        }
    }
    if let Some(row) = &layout.folder {
        for (id, r, _, enabled) in row.controls(layout.scan_pending) {
            if enabled {
                add_btn(id, r, hits);
            }
        }
    }
    if let Some(pages) = &layout.plugin_pages {
        for (id, rect, _, enabled) in pages.controls() {
            if enabled {
                add_btn(id, rect, hits);
            }
        }
    }
    if layout.scan_pending {
        return;
    }
    if let Some(r) = layout.clap_default_paths_toggle {
        add_btn(ID_SETTINGS_CLAP_DEFAULT_PATHS, r, hits);
    }
    if let Some(r) = layout.add_plugin_folder {
        add_btn(ID_SETTINGS_ADD_FOLDER, r, hits);
    }
    if let Some(r) = layout.clap_rescan_btn {
        add_btn(ID_SETTINGS_CLAP_RESCAN, r, hits);
    }
    for row in &layout.clap_rows {
        if let Some(ar) = row.action_rect {
            let wid = match row.action_kind {
                ClapRowAction::Insert(ticket) => ticket.button(row.index),
                ClapRowAction::ReloadWorker(_) => {
                    ID_SETTINGS_CLAP_RELOAD_BASE.child(row.index as u64)
                }
                ClapRowAction::Unquarantine(_) => {
                    ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(row.index as u64)
                }
                ClapRowAction::None => continue,
            };
            add_btn(wid, ar, hits);
        }
    }
}

/// Resolves a click inside the Settings Modal into a `SettingsUiAction` and updates local UI state.
pub fn handle_settings_modal_click(
    id: WidgetId,
    state: &mut SettingsModalState,
    layout: &SettingsModalLayout,
    vm: &SettingsDialogVm,
) -> Option<SettingsUiAction> {
    let pending = state.pending_release.take();
    if id == ID_SETTINGS_CLOSE || id == ID_SETTINGS_DONE || id == ID_SETTINGS_BG {
        state.close();
        return Some(SettingsUiAction::CloseModal);
    }
    for (idx, tab) in SettingsTab::ALL.into_iter().enumerate() {
        if id == ID_SETTINGS_TAB_BASE.child(idx as u64) {
            state.open_tab(tab);
            return Some(SettingsUiAction::SelectTab(tab));
        }
    }
    if id == ID_SETTINGS_AUTOSAVE_TOGGLE {
        return Some(SettingsUiAction::ToggleAutosave(!vm.autosave_enabled));
    }
    if id == ID_SETTINGS_AUTOSAVE_INTERVAL {
        return Some(SettingsUiAction::CycleAutosaveInterval);
    }
    if id == ID_SETTINGS_RECOVERY_TOGGLE {
        return Some(SettingsUiAction::ToggleAutoRecovery(
            !vm.auto_recovery_enabled,
        ));
    }
    if id == ID_SETTINGS_WELCOME_TOGGLE {
        return Some(SettingsUiAction::ToggleWelcomeOnStartup(
            !vm.welcome_on_startup,
        ));
    }
    if id == ID_SETTINGS_CLIP_FADES_TOGGLE {
        return Some(SettingsUiAction::ToggleDefaultClipFades(
            !vm.default_clip_fades,
        ));
    }
    if id == ID_SETTINGS_AUDIO_DRIVER {
        return Some(SettingsUiAction::CycleAudioDriver);
    }
    if id == ID_SETTINGS_AUDIO_DEVICE {
        return Some(SettingsUiAction::CycleOutputDevice);
    }
    for (idx, &(sr, _)) in layout.sr_buttons.iter().enumerate() {
        if id == ID_SETTINGS_AUDIO_SR_BASE.child(idx as u64) {
            return Some(SettingsUiAction::SetSampleRate(sr));
        }
    }
    for (idx, &(buf, _)) in layout.buf_buttons.iter().enumerate() {
        if id == ID_SETTINGS_AUDIO_BUF_BASE.child(idx as u64) {
            return Some(SettingsUiAction::SetBufferSize(buf));
        }
    }
    if id == ID_SETTINGS_METRONOME_VOL_DOWN {
        return Some(SettingsUiAction::AdjustMetronomeVolumeDb(
            (vm.metronome_volume_db - 3.0).clamp(-48.0, 0.0),
        ));
    }
    if id == ID_SETTINGS_METRONOME_VOL_UP {
        return Some(SettingsUiAction::AdjustMetronomeVolumeDb(
            (vm.metronome_volume_db + 3.0).clamp(-48.0, 0.0),
        ));
    }
    if id == ID_SETTINGS_METRONOME_MUTE {
        return Some(SettingsUiAction::ToggleMetronomeMute);
    }
    if id == ID_SETTINGS_METRONOME_ROUTING {
        return Some(SettingsUiAction::CycleMetronomeRouting);
    }
    if id == ID_SETTINGS_COUNT_IN {
        return Some(SettingsUiAction::CycleCountInBars);
    }
    if id == ID_SETTINGS_DAG_WORKERS {
        return Some(SettingsUiAction::CycleDagWorkers);
    }
    if id == ID_SETTINGS_SHORTCUT_SEARCH_CLEAR {
        state.shortcut_query.clear();
        state.scroll_y = 0.0;
        return Some(SettingsUiAction::ClearShortcutSearch);
    }
    if id == ID_SETTINGS_SHORTCUT_RESET_ALL {
        state.capturing_action_id = None;
        return Some(SettingsUiAction::ResetAllShortcuts);
    }
    for &(scope_idx, _) in &layout.shortcut_scopes {
        if id == ID_SETTINGS_SHORTCUT_SCOPE_BASE.child(scope_idx as u64) {
            state.shortcut_scope = scope_idx;
            state.scroll_y = 0.0;
            state.capturing_action_id = None;
            return Some(SettingsUiAction::SelectShortcutScope(scope_idx));
        }
    }
    for row in &layout.shortcut_rows {
        if id == ID_SETTINGS_SHORTCUT_REBIND_BASE.child(row.index as u64) {
            state.capturing_action_id = Some(row.action_id.clone());
            return Some(SettingsUiAction::BeginShortcutCapture(
                row.action_id.clone(),
            ));
        }
        if id == ID_SETTINGS_SHORTCUT_RESET_BASE.child(row.index as u64) {
            if state.capturing_action_id.as_deref() == Some(row.action_id.as_str()) {
                state.capturing_action_id = None;
            }
            return Some(SettingsUiAction::ResetShortcut(row.action_id.clone()));
        }
    }
    for (idx, (kind, _)) in layout.theme_cards.iter().enumerate() {
        if id == ID_SETTINGS_THEME_CARD_BASE.child(idx as u64) {
            return match kind {
                ThemeCardKind::BuiltIn(tid) => Some(SettingsUiAction::SetTheme(*tid)),
                ThemeCardKind::Curated(curated) => {
                    Some(SettingsUiAction::ApplyCuratedTheme(*curated))
                }
                ThemeCardKind::CustomActive(_) => None,
            };
        }
    }
    for (idx, &(craft_opt, _)) in layout.craft_buttons.iter().enumerate() {
        if id == ID_SETTINGS_CRAFT_BASE.child(idx as u64) {
            return Some(SettingsUiAction::SetControlCraft(craft_opt));
        }
    }
    for (idx, &(preset, _)) in layout.backdrop_presets.iter().enumerate() {
        if id == ID_SETTINGS_BACKDROP_PRESET_BASE.child(idx as u64) {
            return Some(SettingsUiAction::SetBackdropPreset(preset));
        }
    }
    if id == ID_SETTINGS_THEME_BACKDROP_IMAGE {
        return Some(SettingsUiAction::PickCustomBackdropImage);
    }
    if id == ID_SETTINGS_THEME_IMPORT_JSON {
        return Some(SettingsUiAction::ImportCustomTheme);
    }
    if id == ID_SETTINGS_THEME_CREATE_FROM_CURRENT {
        return Some(SettingsUiAction::CreateThemeFromCurrent);
    }
    if id == ID_SETTINGS_AMBIENT_MODE {
        return Some(SettingsUiAction::CycleAmbientMode);
    }
    if id == ID_SETTINGS_REDUCED_MOTION {
        return Some(SettingsUiAction::ToggleReducedMotion);
    }
    if id == ID_SETTINGS_REDUCE_TRANSPARENCY {
        return Some(SettingsUiAction::ToggleReduceTransparency);
    }
    if let (Some(row), Some(current)) = (&layout.selected_insert, &vm.selected_insert) {
        if state.open
            && state.tab == SettingsTab::Extensions
            && !row.disabled
            && !current.disabled()
            && row.has_button(id)
        {
            let confirming = pending.as_ref() == Some(current);
            let [primary, secondary] = current.controls(confirming);
            let track = current.track;
            let slot_id = current.slot_id;
            if let Some(conflict) = &current.conflict {
                if confirming && row.confirming && secondary == Some(id) {
                    return Some(SettingsUiAction::ReleaseInsertConflict(
                        track,
                        slot_id,
                        conflict.clone(),
                    ));
                }
                if !confirming && !row.confirming && primary == Some(id) {
                    state.pending_release = Some(current.clone());
                }
                return None;
            }
            if primary == Some(id) {
                return Some(if current.connected {
                    SettingsUiAction::SnapshotExternalInsert { track, slot_id }
                } else {
                    SettingsUiAction::RestoreSavedInsert { track, slot_id }
                });
            }
            if secondary == Some(id) {
                return Some(SettingsUiAction::ForgetSavedInsert { track, slot_id });
            }
        }
    }
    if !state.open || state.tab != SettingsTab::Extensions {
        return None;
    }
    let scanning = vm.plugin_controls_busy() || layout.scan_pending;
    if let Some(row) = &layout.folder {
        let index = row.index;
        if row.count == vm.clap_search_paths.len()
            && state.plugin_folder.min(row.count - 1) == index
            && vm.clap_search_paths.get(index) == Some(&row.path)
        {
            if id == ID_SETTINGS_PREV_FOLDER && index > 0 {
                state.select_plugin_folder(index - 1);
                return None;
            }
            if id == ID_SETTINGS_NEXT_FOLDER && index + 1 < row.count {
                state.select_plugin_folder(index + 1);
                return None;
            }
            if !scanning && id == row.remove_id {
                return Some(SettingsUiAction::RemovePluginSearchPath {
                    index,
                    path: row.path.clone(),
                });
            }
        }
    }
    if let Some(pages) = &layout.plugin_pages {
        if id == ID_SETTINGS_PLUGIN_PREVIOUS && pages.page > 0 {
            state.plugin_page = pages.page - 1;
            return None;
        }
        if id == ID_SETTINGS_PLUGIN_NEXT && pages.page + 1 < pages.total {
            state.plugin_page = pages.page + 1;
            return None;
        }
    }
    if scanning {
        return None;
    }
    if id == ID_SETTINGS_ADD_FOLDER && layout.add_plugin_folder.is_some() {
        return Some(SettingsUiAction::AddPluginSearchPath);
    }
    if id == ID_SETTINGS_CLAP_DEFAULT_PATHS && layout.clap_default_paths_toggle.is_some() {
        return Some(SettingsUiAction::ToggleDefaultClapPaths);
    }
    if id == ID_SETTINGS_CLAP_RESCAN && layout.clap_rescan_btn.is_some() {
        state.plugin_page = 0;
        return Some(SettingsUiAction::RescanClapPlugins);
    }
    for row in &layout.clap_rows {
        if vm
            .clap_plugins
            .get(row.index)
            .is_none_or(|p| p.action() != row.action_kind)
        {
            continue;
        }
        match &row.action_kind {
            ClapRowAction::Insert(ticket) if row.is_insert(id) => {
                return Some(SettingsUiAction::InsertScannedPlugin(*ticket));
            }
            ClapRowAction::ReloadWorker(slot_id)
                if id == ID_SETTINGS_CLAP_RELOAD_BASE.child(row.index as u64) =>
            {
                return Some(SettingsUiAction::ReloadClapWorker(*slot_id));
            }
            ClapRowAction::Unquarantine(path)
                if id == ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(row.index as u64) =>
            {
                return Some(SettingsUiAction::UnquarantineClapPlugin(path.clone()));
            }
            _ => {}
        }
    }
    None
}

/// Handles keyboard input inside the Shortcuts search box or while capturing a shortcut rebind.
/// Returns `(handled, Option<(action_id, key, mods)>)` when a shortcut capture completes.
pub fn handle_settings_key(
    state: &mut SettingsModalState,
    focus: Option<WidgetId>,
    key: Key,
    mods: Modifiers,
) -> (bool, Option<(String, Key, Modifiers)>) {
    if !state.open {
        return (false, None);
    }
    if let Some(target_id) = state.capturing_action_id.clone() {
        if key == Key::Escape && !mods.ctrl && !mods.meta && !mods.alt && !mods.shift {
            state.capturing_action_id = None;
            return (true, None);
        }
        state.capturing_action_id = None;
        return (true, Some((target_id, key, mods)));
    }
    if state.tab == SettingsTab::Shortcuts
        && focus == Some(ID_SETTINGS_SHORTCUT_SEARCH)
        && !mods.ctrl
        && !mods.alt
        && !mods.meta
    {
        match key {
            Key::Delete | Key::Char('\u{8}') => {
                state.shortcut_query.pop();
                state.scroll_y = 0.0;
                return (true, None);
            }
            Key::Space => {
                state.shortcut_query.push(' ');
                state.scroll_y = 0.0;
                return (true, None);
            }
            Key::Char(c) if !c.is_control() => {
                state.shortcut_query.push(c);
                state.scroll_y = 0.0;
                return (true, None);
            }
            Key::Escape => {
                state.shortcut_query.clear();
                state.scroll_y = 0.0;
                return (true, None);
            }
            _ => {}
        }
    }
    if key == Key::Escape {
        state.close();
        return (true, None);
    }
    (false, None)
}

/// Paints the non-blurred Settings Modal card (`opaque_over_glass: true`, zero blur over text).
pub fn paint_settings_modal(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    state: &SettingsModalState,
    vm: &SettingsDialogVm,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    // Modal scrim
    ctx.cmds.push(Command::Rect {
        rect: layout.win,
        radius: 0.0,
        color: pal.shade.with_alpha(0.38),
    });

    // Crisp, opaque, elevated card with zero Backdrop::Blur over text
    let card_opts = FloatGlassOptions {
        radius: radius::FLOAT,
        border_color: Some(pal.line_strong),
        opaque_over_glass: true,
        reduce_transparency: true,
        fill_override: Some(pal.raised),
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, card_opts, pal, ctx.craft, ctx.cmds);

    // Header
    let gear_r = Rect::new(layout.header.x, layout.header.center().y - 7.0, 14.0, 14.0);
    draw_icon(Icon::Gear, gear_r, pal.sub, ctx.cmds);
    ctx.text.draw_label(
        "偏好设置",
        &type_scale::LABEL_13.with_weight(600),
        Rect::new(
            gear_r.right() + 8.0,
            layout.header.y,
            72.0,
            layout.header.height,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        state.tab.label(),
        &type_scale::SMALL_10_5,
        Rect::new(
            gear_r.right() + 82.0,
            layout.header.y,
            (layout.close_btn.x - gear_r.right() - 92.0).max(0.0),
            layout.header.height,
        ),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.close_btn,
        None,
        Some(Icon::Close),
        PillVariant::Ghost,
        WidgetState::from_input(ID_SETTINGS_CLOSE, input),
    );

    // Header seam
    draw_seam(
        Point::new(layout.header.x, layout.header.bottom() + 6.0),
        Point::new(layout.header.right(), layout.header.bottom() + 6.0),
        pal,
        ctx.cmds,
    );

    // Left Grouped Navigation Rail
    draw_well(
        layout.nav_rail,
        radius::CARD,
        Some(pal.sheet_2),
        pal,
        ctx.cmds,
    );
    ctx.cmds.push(Command::PushRoundedClip {
        rect: layout.nav_rail,
        radius: radius::CARD,
    });
    for group in &layout.nav_groups {
        ctx.text.draw_label(
            group.heading,
            &type_scale::CAPTION_10.with_weight(600),
            group.heading_rect,
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        for &(idx, tab, item_r) in &group.items {
            let wid = ID_SETTINGS_TAB_BASE.child(idx as u64);
            let active = tab == state.tab;
            let hovered = input.hovered() == Some(wid);
            let pressed = input.is_pressed(wid);
            if active || pressed || hovered {
                ctx.cmds.push(Command::RoundedRect {
                    rect: item_r,
                    radii: [radius::CONTROL; 4],
                    fill: if active {
                        pal.raised
                    } else if pressed {
                        pal.sheet_3
                    } else {
                        pal.sheet_3.with_alpha(0.75)
                    },
                    border_width: if active { 1.0 } else { 0.0 },
                    border_color: if active {
                        pal.line_strong
                    } else {
                        Color::TRANSPARENT
                    },
                });
            }
            if active {
                ctx.cmds.push(Command::RoundedRect {
                    rect: Rect::new(item_r.x + 2.0, item_r.y + 6.0, 3.0, item_r.height - 12.0),
                    radii: [1.5; 4],
                    fill: pal.select,
                    border_width: 0.0,
                    border_color: Color::TRANSPARENT,
                });
            }
            let icon_r = Rect::new(item_r.x + 11.0, item_r.center().y - 6.5, 13.0, 13.0);
            draw_icon(
                tab.icon(),
                icon_r,
                if active {
                    pal.select
                } else if hovered {
                    pal.sub
                } else {
                    pal.muted
                },
                ctx.cmds,
            );
            ctx.text.draw_label(
                tab.label(),
                if active {
                    &type_scale::LABEL_12
                } else {
                    &type_scale::BODY_12
                },
                Rect::new(
                    icon_r.right() + 8.0,
                    item_r.y,
                    (item_r.right() - icon_r.right() - 14.0).max(20.0),
                    item_r.height,
                ),
                TextAlign::Start,
                if active {
                    pal.ink
                } else if hovered {
                    pal.sub
                } else {
                    pal.muted
                },
                ctx.cmds,
            );
        }
    }
    // Bottom active theme/craft pill inside nav rail if room allows
    let nav_bottom_y = layout
        .nav_groups
        .last()
        .and_then(|g| g.items.last())
        .map_or(layout.nav_rail.y + 20.0, |(_, _, r)| r.bottom() + 14.0);
    if layout.nav_rail.bottom() - nav_bottom_y >= 54.0 {
        let info_r = Rect::new(
            layout.nav_rail.x + 10.0,
            layout.nav_rail.bottom() - 52.0,
            (layout.nav_rail.width - 20.0).max(40.0),
            42.0,
        );
        draw_well(info_r, radius::CONTROL, Some(pal.sheet), pal, ctx.cmds);
        let craft_lbl = craft_display_label(
            ws.craft_override
                .unwrap_or_else(|| ws.active_craft().control_craft),
        );
        ctx.text.draw_label(
            ws.active_theme_name(),
            &type_scale::LABEL_12,
            Rect::new(
                info_r.x + 8.0,
                info_r.y + 4.0,
                (info_r.width - 16.0).max(20.0),
                16.0,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let sub_lbl = format!("材质：{craft_lbl}");
        ctx.text.draw_label(
            &sub_lbl,
            &type_scale::CAPTION_10,
            Rect::new(
                info_r.x + 8.0,
                info_r.y + 21.0,
                (info_r.width - 16.0).max(20.0),
                14.0,
            ),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
    }
    ctx.cmds.push(Command::PopClip);

    // Body
    ctx.cmds.push(Command::PushRoundedClip {
        rect: layout.body,
        radius: radius::CARD,
    });
    match state.tab {
        SettingsTab::General => paint_general_tab(ctx, layout, vm, input),
        SettingsTab::Audio => paint_audio_tab(ctx, layout, vm, input),
        SettingsTab::Shortcuts => paint_shortcuts_tab(ctx, layout, state, vm, input),
        SettingsTab::Theme => paint_theme_tab(ctx, layout, vm, ws, input),
        SettingsTab::Extensions => paint_extensions_tab(ctx, layout, vm, input),
    }
    ctx.cmds.push(Command::PopClip);

    // Footer
    ctx.cmds.push(Command::Line {
        from: Point::new(layout.footer.x, layout.footer.y - 4.0),
        to: Point::new(layout.footer.right(), layout.footer.y - 4.0),
        width: 1.0,
        color: pal.line,
    });
    let hint_limit = if let Some(pages) = &layout.plugin_pages {
        for (id, rect, label, enabled) in pages.controls() {
            draw_pill_button(
                ctx,
                rect,
                Some(label),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(id, input).disabled(!enabled),
            );
        }
        ctx.text.draw_label(
            &format!("{} / {}", pages.page + 1, pages.total),
            &type_scale::LABEL_12,
            Rect::new(
                pages.previous.right(),
                layout.footer.y,
                pages.next.x - pages.previous.right(),
                layout.footer.height,
            ),
            TextAlign::Center,
            pal.ink,
            ctx.cmds,
        );
        pages.previous.x
    } else {
        layout.done_btn.x
    };
    let hint_text = if state.tab == SettingsTab::Extensions {
        if vm.scan_pending {
            "关闭设置可取消扫描"
        } else if vm.plugin_job_pending {
            "当前操作完成后可修改扫描目录。"
        } else {
            "仅对信任的插件解除隔离，然后点「重新扫描」。"
        }
    } else if state.tab == SettingsTab::Audio {
        "驱动、设备、采样率与缓冲只保存为偏好，不切换当前输出。导出采样率可在「导出」菜单单独选择。"
    } else if state.capturing_action_id.is_some() {
        "按下新的组合键，按 Esc 取消"
    } else {
        "设置即时生效 · 按 Esc 关闭"
    };
    ctx.text.draw_label(
        hint_text,
        &type_scale::SMALL_10_5,
        Rect::new(
            layout.footer.x,
            layout.footer.y,
            (hint_limit - layout.footer.x - 10.0).max(0.0),
            layout.footer.height,
        ),
        TextAlign::Start,
        if state.capturing_action_id.is_some() {
            pal.select
        } else {
            pal.muted
        },
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.done_btn,
        Some(if state.tab == SettingsTab::Extensions && vm.scan_pending {
            "取消并关闭"
        } else {
            "完成"
        }),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_SETTINGS_DONE, input),
    );
}

fn draw_settings_card(ctx: &mut PaintCtx<'_>, rect: Rect, active: bool) {
    let pal = ctx.palette;
    let r = 10.0;
    ctx.cmds.push(Command::Shadow {
        rect,
        radius: r,
        blur: if active { 10.0 } else { 5.0 },
        spread: 0.0,
        offset: Point::new(0.0, 2.0),
        color: pal.shade.with_alpha(if active { 0.22 } else { 0.12 }),
    });
    ctx.cmds.push(Command::RoundedRect {
        rect,
        radii: [r; 4],
        fill: pal.sheet,
        border_width: if active { 1.5 } else { 1.0 },
        border_color: if active { pal.select } else { pal.line },
    });
    ctx.cmds.push(Command::Line {
        from: Point::new(rect.x + r, rect.y + 1.0),
        to: Point::new(rect.right() - r, rect.y + 1.0),
        width: 1.0,
        color: pal.light,
    });
}

fn paint_setting_row_frame(ctx: &mut PaintCtx<'_>, rect: Rect) {
    draw_settings_card(ctx, rect, false);
}

fn paint_row_labels(
    ctx: &mut PaintCtx<'_>,
    row: Rect,
    title: &str,
    subtitle: &str,
    right_limit: f32,
) {
    let pal = ctx.palette;
    let w = (right_limit - row.x - 18.0).max(40.0);
    let (title_y, title_h, sub_y, sub_h) = if row.height < 40.0 {
        (row.y + 2.0, 15.0, row.y + 17.0, 14.0)
    } else {
        (row.y + 4.0, 17.0, row.y + 21.0, 15.0)
    };
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_12,
        Rect::new(row.x + 12.0, title_y, w, title_h),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        subtitle,
        &type_scale::SMALL_10_5,
        Rect::new(row.x + 12.0, sub_y, w, sub_h),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );
}

fn paint_general_tab(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    vm: &SettingsDialogVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    let body = layout.body;
    let cols = if body.width >= 600.0 { 2usize } else { 1usize };
    let gap = 10.0;
    let col_w = ((body.width - gap * (cols as f32 - 1.0)) / cols as f32).max(200.0);
    let top_h = if cols == 2 { 112.0 } else { 88.0 };
    let bot_h = if cols == 2 { 92.0 } else { 60.0 };

    let c0 = Rect::new(body.x, body.y, col_w, top_h);
    draw_settings_card(ctx, c0, vm.autosave_enabled);
    if let Some(tr) = layout.autosave_toggle {
        ctx.text.draw_label(
            "自动保存与恢复检查点",
            &type_scale::LABEL_13.with_weight(600),
            Rect::new(
                c0.x + 14.0,
                c0.y + 12.0,
                (tr.x - c0.x - 22.0).max(40.0),
                18.0,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            "定时在 .purloom-recovery/ 原子写入快照",
            &type_scale::SMALL_10_5,
            Rect::new(
                c0.x + 14.0,
                c0.y + 32.0,
                (tr.x - c0.x - 22.0).max(40.0),
                16.0,
            ),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.autosave_enabled { 1.0 } else { 0.0 },
            Some(pal.run),
            WidgetState::from_input(ID_SETTINGS_AUTOSAVE_TOGGLE, input),
        );
    }
    if let Some(cr) = layout.autosave_interval {
        ctx.cmds.push(Command::Line {
            from: Point::new(c0.x + 14.0, cr.y - 8.0),
            to: Point::new(c0.right() - 14.0, cr.y - 8.0),
            width: 1.0,
            color: pal.line,
        });
        ctx.text.draw_label(
            "检查点间隔",
            &type_scale::LABEL_12,
            Rect::new(c0.x + 14.0, cr.y, (cr.x - c0.x - 22.0).max(40.0), cr.height),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        let lbl = format!("每 {} 秒", vm.autosave_interval_secs);
        draw_select_chip(
            ctx,
            cr,
            &lbl,
            WidgetState::from_input(ID_SETTINGS_AUTOSAVE_INTERVAL, input),
        );
    }

    let c1 = if cols == 2 {
        Rect::new(body.x + col_w + gap, body.y, col_w, top_h)
    } else {
        Rect::new(body.x, c0.bottom() + gap, col_w, bot_h)
    };
    if let Some(tr) = layout.recovery_toggle {
        draw_settings_card(ctx, c1, vm.auto_recovery_enabled);
        ctx.text.draw_label(
            "启动崩溃恢复日志",
            &type_scale::LABEL_13.with_weight(600),
            Rect::new(
                c1.x + 14.0,
                c1.y + 12.0,
                (tr.x - c1.x - 22.0).max(40.0),
                18.0,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            "异常退出后校验 BLAKE3 完整性并提示恢复",
            &type_scale::SMALL_10_5,
            Rect::new(c1.x + 14.0, c1.y + 34.0, (c1.width - 28.0).max(40.0), 16.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        if cols == 2 {
            let badge = Rect::new(c1.x + 14.0, c1.bottom() - 32.0, 118.0, 20.0);
            draw_well(badge, 6.0, Some(pal.well), pal, ctx.cmds);
            ctx.text.draw_label(
                "BLAKE3 · 原子校验",
                &type_scale::CAPTION_10,
                badge,
                TextAlign::Center,
                pal.sub,
                ctx.cmds,
            );
        }
        draw_toggle_switch(
            ctx,
            tr,
            if vm.auto_recovery_enabled { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_RECOVERY_TOGGLE, input),
        );
    }

    let row2_y = if cols == 2 {
        c0.bottom() + gap
    } else {
        c1.bottom() + gap
    };
    let c2 = Rect::new(body.x, row2_y, col_w, bot_h);
    if let Some(tr) = layout.welcome_toggle {
        draw_settings_card(ctx, c2, vm.welcome_on_startup);
        ctx.text.draw_label(
            "启动时打开示例工作区",
            &type_scale::LABEL_13.with_weight(600),
            Rect::new(
                c2.x + 14.0,
                c2.y + 12.0,
                (tr.x - c2.x - 22.0).max(40.0),
                18.0,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            "未指定工程目录时自动载入干净起步工程",
            &type_scale::SMALL_10_5,
            Rect::new(c2.x + 14.0, c2.y + 34.0, (c2.width - 28.0).max(40.0), 16.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.welcome_on_startup { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_WELCOME_TOGGLE, input),
        );
    }

    let c3 = if cols == 2 {
        Rect::new(body.x + col_w + gap, row2_y, col_w, bot_h)
    } else {
        Rect::new(body.x, c2.bottom() + gap, col_w, bot_h)
    };
    if let Some(tr) = layout.clip_fades_toggle {
        draw_settings_card(ctx, c3, vm.default_clip_fades);
        ctx.text.draw_label(
            "默认防爆音边缘淡化",
            &type_scale::LABEL_13.with_weight(600),
            Rect::new(
                c3.x + 14.0,
                c3.y + 12.0,
                (tr.x - c3.x - 22.0).max(40.0),
                18.0,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let sub = format!(
            "新建或裁切音频片段自动加 {:.1} ms 微淡化",
            vm.default_fade_ms
        );
        ctx.text.draw_label(
            &sub,
            &type_scale::SMALL_10_5,
            Rect::new(c3.x + 14.0, c3.y + 34.0, (c3.width - 28.0).max(40.0), 16.0),
            TextAlign::Start,
            pal.muted,
            ctx.cmds,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.default_clip_fades { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_CLIP_FADES_TOGGLE, input),
        );
    }
}

fn paint_audio_tab(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    vm: &SettingsDialogVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    let body = layout.body;
    let compact_h = body.height < 460.0;
    let two_col = body.width >= 660.0;
    let gap = if compact_h { 7.0 } else { 10.0 };
    let hero_h = if compact_h { 52.0 } else { 62.0 };

    let hero = Rect::new(body.x, body.y, body.width, hero_h);
    let oled_fill = Color::rgb(0x12, 0x15, 0x1B);
    let oled_rim = Color::rgba(0xEC, 0xF0, 0xF8, 0x1A);
    let oled_ink = Color::rgb(0xF2, 0xF5, 0xFA);
    let oled_sub = Color::rgb(0x8E, 0x98, 0xAA);
    ctx.cmds.push(Command::Shadow {
        rect: hero,
        radius: 10.0,
        blur: 8.0,
        spread: 0.0,
        offset: Point::new(0.0, 2.0),
        color: Color::rgba(0, 0, 0, 72),
    });
    ctx.cmds.push(Command::RoundedRect {
        rect: hero,
        radii: [10.0; 4],
        fill: oled_fill,
        border_width: 1.0,
        border_color: oled_rim,
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(hero.x + 18.0, hero.center().y),
        radius: 4.0,
        color: if vm.output.has_device() {
            pal.run
        } else if vm.output.state == OutputStateVm::Failed {
            pal.record
        } else {
            oled_sub
        },
    });
    let sr_str = vm.output.rate_label();
    let lat_str = vm.output.buffer_label(vm.latency_ms);
    let workers_str = format!("{} 线程", vm.dag_workers);
    let device = match vm.output_device.as_str() {
        "System Default Output" => "系统默认输出",
        other => other,
    };
    let driver = match vm.driver_name.as_str() {
        "Null" => "静音",
        other => other,
    };
    let route = match vm.metronome_routing.as_str() {
        "Master" => "主输出",
        "Cue Bus" => "耳机监听",
        "Master + Cue" => "主输出和监听",
        other => other,
    };
    let metrics = [
        ("当前输出", vm.output.label()),
        ("采样率", sr_str.as_str()),
        ("缓冲 / 延迟", lat_str.as_str()),
        ("并行渲染", workers_str.as_str()),
    ];
    let inner_x = hero.x + 32.0;
    let col_step = ((hero.width - 44.0) / 4.0).max(80.0);
    for (i, (k, v)) in metrics.iter().enumerate() {
        let mx = inner_x + i as f32 * col_step;
        if i > 0 {
            ctx.cmds.push(Command::Line {
                from: Point::new(mx - 8.0, hero.y + 12.0),
                to: Point::new(mx - 8.0, hero.bottom() - 12.0),
                width: 1.0,
                color: oled_rim,
            });
        }
        ctx.text.draw_label(
            k,
            &type_scale::CAPTION_10,
            Rect::new(mx, hero.y + 8.0, col_step - 12.0, 14.0),
            TextAlign::Start,
            oled_sub,
            ctx.cmds,
        );
        ctx.text.draw_label(
            v,
            &type_scale::READOUT_11.with_size(13.0).with_weight(600),
            Rect::new(mx, hero.y + 24.0, col_step - 12.0, 22.0),
            TextAlign::Start,
            oled_ink,
            ctx.cmds,
        );
    }

    let mut y = hero.bottom() + gap;

    if two_col {
        let col_w = ((body.width - gap) * 0.5).floor();
        let r_col_x = body.x + col_w + gap;
        let r_col_w = (body.width - col_w - gap).max(160.0);

        let row1_h = if compact_h { 64.0 } else { 72.0 };
        if let Some(dr) = layout.driver_chip {
            let card = Rect::new(body.x, y, col_w, row1_h);
            draw_settings_card(ctx, card, false);
            ctx.text.draw_label(
                "首选驱动",
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(card.x + 12.0, card.y + 10.0, card.width - 24.0, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                dr,
                driver,
                WidgetState::from_input(ID_SETTINGS_AUDIO_DRIVER, input),
            );
        }
        if let Some(dev_r) = layout.device_chip {
            let card = Rect::new(r_col_x, y, r_col_w, row1_h);
            draw_settings_card(ctx, card, false);
            ctx.text.draw_label(
                "首选输出设备",
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(card.x + 12.0, card.y + 10.0, card.width - 24.0, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                dev_r,
                device,
                WidgetState::from_input(ID_SETTINGS_AUDIO_DEVICE, input),
            );
        }
        y += row1_h + gap;

        let row2_h = if compact_h { 68.0 } else { 76.0 };
        if !layout.sr_buttons.is_empty() {
            let card = Rect::new(body.x, y, col_w, row2_h);
            draw_settings_card(ctx, card, false);
            ctx.text.draw_label(
                "首选采样率",
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(card.x + 12.0, card.y + 10.0, card.width - 24.0, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            for (idx, &(sr, br)) in layout.sr_buttons.iter().enumerate() {
                let lbl = match sr {
                    44_100 => "44.1 kHz".to_owned(),
                    48_000 => "48 kHz".to_owned(),
                    96_000 => "96 kHz".to_owned(),
                    other => format!("{:.1}k", other as f32 / 1000.0),
                };
                draw_pill_button(
                    ctx,
                    br,
                    Some(&lbl),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(ID_SETTINGS_AUDIO_SR_BASE.child(idx as u64), input)
                        .active(vm.sample_rate == sr),
                );
            }
        }
        if !layout.buf_buttons.is_empty() {
            let card = Rect::new(r_col_x, y, r_col_w, row2_h);
            draw_settings_card(ctx, card, false);
            ctx.text.draw_label(
                "首选缓冲大小 · 帧",
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(card.x + 12.0, card.y + 10.0, card.width - 24.0, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            for (idx, &(buf, br)) in layout.buf_buttons.iter().enumerate() {
                let lbl = buf.to_string();
                draw_pill_button(
                    ctx,
                    br,
                    Some(&lbl),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(ID_SETTINGS_AUDIO_BUF_BASE.child(idx as u64), input)
                        .active(vm.buffer_size == buf),
                );
            }
        }
        y += row2_h + gap;

        let row3_h = if compact_h { 70.0 } else { 78.0 };
        if let (Some(down), Some(up), Some(mute)) =
            (layout.met_vol_down, layout.met_vol_up, layout.met_mute)
        {
            let card = Rect::new(body.x, y, col_w, row3_h);
            draw_settings_card(ctx, card, false);
            ctx.text.draw_label(
                "节拍器电平",
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(card.x + 12.0, card.y + 10.0, card.width - 24.0, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_pill_button(
                ctx,
                down,
                None,
                Some(Icon::Minus),
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_METRONOME_VOL_DOWN, input),
            );
            let readout_r = Rect::new(
                down.right() + 6.0,
                down.y,
                (up.x - down.right() - 12.0).max(40.0),
                down.height,
            );
            draw_well(readout_r, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
            let vol_lbl = if vm.metronome_muted {
                "已静音".to_owned()
            } else {
                format!("{:+.0} dB", vm.metronome_volume_db)
            };
            ctx.text.draw_label(
                &vol_lbl,
                &type_scale::READOUT_11,
                readout_r,
                TextAlign::Center,
                if vm.metronome_muted {
                    pal.muted
                } else {
                    pal.ink
                },
                ctx.cmds,
            );
            draw_pill_button(
                ctx,
                up,
                None,
                Some(Icon::Plus),
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_METRONOME_VOL_UP, input),
            );
            draw_pill_button(
                ctx,
                mute,
                Some(if vm.metronome_muted {
                    "已静音"
                } else {
                    "静音"
                }),
                None,
                PillVariant::Tinted(pal.record),
                WidgetState::from_input(ID_SETTINGS_METRONOME_MUTE, input)
                    .active(vm.metronome_muted),
            );
        }
        if let (Some(routing), Some(count_in)) = (layout.met_routing, layout.count_in) {
            let card = Rect::new(r_col_x, y, r_col_w, row3_h);
            draw_settings_card(ctx, card, false);
            ctx.text.draw_label(
                "节拍器路由 · Shift + 录音启用预备拍",
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(card.x + 12.0, card.y + 10.0, card.width - 24.0, 16.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                routing,
                route,
                WidgetState::from_input(ID_SETTINGS_METRONOME_ROUTING, input),
            );
            let count_lbl = match vm.count_in_bars {
                0 => "预备拍: 关".to_owned(),
                n => format!("预备拍: {n} 小节"),
            };
            draw_select_chip(
                ctx,
                count_in,
                &count_lbl,
                WidgetState::from_input(ID_SETTINGS_COUNT_IN, input),
            );
        }
        y += row3_h + gap;

        let row4_h = if compact_h { 48.0 } else { 58.0 };
        if let Some(dag_r) = layout.dag_workers {
            let card = Rect::new(body.x, y, body.width, row4_h);
            draw_settings_card(ctx, card, false);
            paint_row_labels(ctx, card, "并行处理线程", "停止播放和录音后可调整", dag_r.x);
            let lbl = format!("{} 个线程", vm.dag_workers);
            draw_select_chip(
                ctx,
                dag_r,
                &lbl,
                WidgetState::from_input(ID_SETTINGS_DAG_WORKERS, input),
            );
        }
    } else {
        let row_h = 38.0;
        if let Some(dr) = layout.driver_chip {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "首选驱动", "仅保存偏好", dr.x);
            draw_select_chip(
                ctx,
                dr,
                driver,
                WidgetState::from_input(ID_SETTINGS_AUDIO_DRIVER, input),
            );
            y += row_h + 6.0;
        }
        if let Some(dev_r) = layout.device_chip {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "首选输出设备", "仅保存偏好", dev_r.x);
            draw_select_chip(
                ctx,
                dev_r,
                device,
                WidgetState::from_input(ID_SETTINGS_AUDIO_DEVICE, input),
            );
            y += row_h + 6.0;
        }
        if let Some((_, first_sr)) = layout.sr_buttons.first() {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "首选采样率", "不影响导出", first_sr.x);
            for (idx, &(sr, br)) in layout.sr_buttons.iter().enumerate() {
                let lbl = format!("{:.1}k", sr as f32 / 1000.0);
                draw_pill_button(
                    ctx,
                    br,
                    Some(&lbl),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(ID_SETTINGS_AUDIO_SR_BASE.child(idx as u64), input)
                        .active(vm.sample_rate == sr),
                );
            }
            y += row_h + 6.0;
        }
        if let Some((_, first_buf)) = layout.buf_buttons.first() {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "首选缓冲大小", "单位：帧", first_buf.x);
            for (idx, &(buf, br)) in layout.buf_buttons.iter().enumerate() {
                let lbl = buf.to_string();
                draw_pill_button(
                    ctx,
                    br,
                    Some(&lbl),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(ID_SETTINGS_AUDIO_BUF_BASE.child(idx as u64), input)
                        .active(vm.buffer_size == buf),
                );
            }
            y += row_h + 6.0;
        }
        if let (Some(down), Some(up), Some(mute)) =
            (layout.met_vol_down, layout.met_vol_up, layout.met_mute)
        {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "节拍器", "节拍音量", down.x);
            draw_pill_button(
                ctx,
                down,
                None,
                Some(Icon::Minus),
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_METRONOME_VOL_DOWN, input),
            );
            let readout_r = Rect::new(
                down.right() + 4.0,
                down.y,
                (up.x - down.right() - 8.0).max(32.0),
                down.height,
            );
            draw_well(readout_r, radius::CONTROL, None, pal, ctx.cmds);
            let vol_lbl = if vm.metronome_muted {
                "已静音".to_owned()
            } else {
                format!("{:+.0} dB", vm.metronome_volume_db)
            };
            ctx.text.draw_label(
                &vol_lbl,
                &type_scale::READOUT_11,
                readout_r,
                TextAlign::Center,
                if vm.metronome_muted {
                    pal.muted
                } else {
                    pal.ink
                },
                ctx.cmds,
            );
            draw_pill_button(
                ctx,
                up,
                None,
                Some(Icon::Plus),
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_METRONOME_VOL_UP, input),
            );
            draw_pill_button(
                ctx,
                mute,
                Some(if vm.metronome_muted {
                    "已静音"
                } else {
                    "静音"
                }),
                None,
                PillVariant::Tinted(pal.record),
                WidgetState::from_input(ID_SETTINGS_METRONOME_MUTE, input)
                    .active(vm.metronome_muted),
            );
            y += row_h + 6.0;
        }
        if let (Some(routing), Some(count_in)) = (layout.met_routing, layout.count_in) {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "输出与预备拍", "Shift + 录音", routing.x);
            draw_select_chip(
                ctx,
                routing,
                route,
                WidgetState::from_input(ID_SETTINGS_METRONOME_ROUTING, input),
            );
            let count_lbl = match vm.count_in_bars {
                0 => "关闭".to_owned(),
                n => format!("{n} 小节"),
            };
            draw_select_chip(
                ctx,
                count_in,
                &count_lbl,
                WidgetState::from_input(ID_SETTINGS_COUNT_IN, input),
            );
            y += row_h + 6.0;
        }
        if let Some(dag_r) = layout.dag_workers {
            let row = Rect::new(body.x, y, body.width, row_h);
            paint_setting_row_frame(ctx, row);
            paint_row_labels(ctx, row, "并行处理线程", "音频并行处理", dag_r.x);
            let lbl = format!("{} 个线程", vm.dag_workers);
            draw_select_chip(
                ctx,
                dag_r,
                &lbl,
                WidgetState::from_input(ID_SETTINGS_DAG_WORKERS, input),
            );
        }
    }
}

fn paint_shortcuts_tab(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    state: &SettingsModalState,
    vm: &SettingsDialogVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    if let Some(sr) = layout.shortcut_search {
        let focused = input.focus() == Some(ID_SETTINGS_SHORTCUT_SEARCH);
        let _ = draw_search_field(
            ctx,
            sr,
            &state.shortcut_query,
            "搜索命令或快捷键，如「播放」或 Ctrl+S",
            WidgetState::from_input(ID_SETTINGS_SHORTCUT_SEARCH, input).focused(focused),
        );
    }
    if let Some(rr) = layout.shortcut_reset_all {
        draw_pill_button(
            ctx,
            rr,
            Some("全部重置"),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_SETTINGS_SHORTCUT_RESET_ALL, input),
        );
    }
    for &(scope_idx, sr) in &layout.shortcut_scopes {
        let lbl = shortcut_labels::scope(SHORTCUT_SCOPES.get(scope_idx).copied().unwrap_or("All"));
        draw_pill_button(
            ctx,
            sr,
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(
                ID_SETTINGS_SHORTCUT_SCOPE_BASE.child(scope_idx as u64),
                input,
            )
            .active(state.shortcut_scope == scope_idx),
        );
    }

    let filtered = filtered_shortcuts(vm, state);
    if layout.shortcut_rows.is_empty() {
        let empty_r = Rect::new(layout.body.x, layout.body.y + 80.0, layout.body.width, 40.0);
        ctx.text.draw_label(
            "没有匹配的命令或快捷键。",
            &type_scale::BODY_12,
            empty_r,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
        return;
    }

    for r_lay in &layout.shortcut_rows {
        let Some(entry) = filtered.get(r_lay.index) else {
            continue;
        };
        let capturing = state.capturing_action_id.as_deref() == Some(entry.action_id.as_str());
        let label = shortcut_labels::action(&entry.action_id, &entry.label);
        let scope = shortcut_labels::scope(&entry.scope);
        let conflict = entry
            .conflict
            .as_deref()
            .and_then(|message| message.strip_prefix("Conflict: "))
            .map(|id| format!("与「{}」冲突", shortcut_labels::action(id, id)));
        let detail = conflict
            .as_deref()
            .or(entry.conflict.as_deref())
            .unwrap_or(scope);
        draw_settings_card(ctx, r_lay.row_rect, capturing);
        let text_w = (r_lay.rebind_rect.x - r_lay.row_rect.x - 18.0).max(40.0);
        if r_lay.row_rect.height >= 40.0 {
            ctx.text.draw_label(
                label,
                &type_scale::LABEL_12,
                Rect::new(
                    r_lay.row_rect.x + 12.0,
                    r_lay.row_rect.y + 5.0,
                    text_w,
                    16.0,
                ),
                TextAlign::Start,
                if entry.conflict.is_some() {
                    pal.record
                } else {
                    pal.ink
                },
                ctx.cmds,
            );
            ctx.text.draw_label(
                detail,
                &type_scale::CAPTION_10,
                Rect::new(
                    r_lay.row_rect.x + 12.0,
                    r_lay.row_rect.y + 22.0,
                    text_w,
                    14.0,
                ),
                TextAlign::Start,
                if entry.conflict.is_some() {
                    pal.record
                } else {
                    pal.muted
                },
                ctx.cmds,
            );
        } else {
            let title = format!("{label}  ·  {detail}");
            ctx.text.draw_label(
                &title,
                &type_scale::BODY_12,
                Rect::new(
                    r_lay.row_rect.x + 10.0,
                    r_lay.row_rect.y,
                    text_w,
                    r_lay.row_rect.height,
                ),
                TextAlign::Start,
                if entry.conflict.is_some() {
                    pal.record
                } else {
                    pal.ink
                },
                ctx.cmds,
            );
        }

        let bind_label = if capturing {
            "请按键…"
        } else if entry.binding.is_empty() {
            "未绑定"
        } else {
            entry.binding.as_str()
        };
        draw_pill_button(
            ctx,
            r_lay.rebind_rect,
            Some(bind_label),
            None,
            if capturing {
                PillVariant::Tinted(pal.select)
            } else {
                PillVariant::Neutral
            },
            WidgetState::from_input(
                ID_SETTINGS_SHORTCUT_REBIND_BASE.child(r_lay.index as u64),
                input,
            )
            .active(capturing),
        );
        if let Some(reset_r) = r_lay.reset_rect {
            draw_pill_button(
                ctx,
                reset_r,
                Some("重置"),
                None,
                PillVariant::Ghost,
                WidgetState::from_input(
                    ID_SETTINGS_SHORTCUT_RESET_BASE.child(r_lay.index as u64),
                    input,
                ),
            );
        }
    }
}

fn craft_display_label(craft: ControlCraft) -> &'static str {
    match craft {
        ControlCraft::Glaze => "釉面",
        ControlCraft::Letterpress => "压印",
        ControlCraft::Frost => "磨砂",
        ControlCraft::Anodized => "阳极氧化",
    }
}

fn theme_builtin_subtitle(tid: ThemeId) -> &'static str {
    match tid {
        ThemeId::Day => "釉面 · 棉纸",
        ThemeId::Night => "釉面 · 月光玻璃",
        ThemeId::Meadow => "釉面 · 草木亚麻",
        ThemeId::Tide => "釉面 · 海沙玻璃",
    }
}

fn active_backdrop_preset(ws: &Workspace) -> Option<BackdropPresetKind> {
    if ws.custom_backdrop_image.is_some() {
        return None;
    }
    match ws
        .custom_theme_pack
        .as_ref()
        .and_then(|p| p.backdrop.as_ref())
    {
        None => Some(BackdropPresetKind::Auto),
        Some(BackdropSpec::Solid) => Some(BackdropPresetKind::Solid),
        Some(BackdropSpec::Shader {
            shader: BackdropShaderKind::TideOcean,
            ..
        }) => Some(BackdropPresetKind::TideOcean),
        Some(BackdropSpec::Shader {
            shader: BackdropShaderKind::GradientWave,
            ..
        }) => Some(BackdropPresetKind::GradientWave),
        Some(BackdropSpec::Shader { .. }) => Some(BackdropPresetKind::Auto),
        Some(BackdropSpec::Image { .. }) => None,
    }
}

const MINI_WAVE_PEAKS: [(f32, f32); 18] = [
    (-0.22, 0.25),
    (-0.88, 0.92),
    (-0.62, 0.68),
    (-0.41, 0.44),
    (-0.24, 0.28),
    (-0.78, 0.82),
    (-0.52, 0.55),
    (-0.30, 0.34),
    (-0.92, 0.95),
    (-0.64, 0.66),
    (-0.38, 0.42),
    (-0.20, 0.22),
    (-0.72, 0.76),
    (-0.48, 0.52),
    (-0.28, 0.30),
    (-0.58, 0.62),
    (-0.32, 0.34),
    (-0.14, 0.16),
];

const MINI_MIDI_NOTES: [MiniMidiNote; 7] = [
    MiniMidiNote {
        start_norm: 0.04,
        len_norm: 0.22,
        pitch_norm: 0.28,
    },
    MiniMidiNote {
        start_norm: 0.04,
        len_norm: 0.22,
        pitch_norm: 0.62,
    },
    MiniMidiNote {
        start_norm: 0.28,
        len_norm: 0.18,
        pitch_norm: 0.46,
    },
    MiniMidiNote {
        start_norm: 0.48,
        len_norm: 0.20,
        pitch_norm: 0.76,
    },
    MiniMidiNote {
        start_norm: 0.50,
        len_norm: 0.18,
        pitch_norm: 0.34,
    },
    MiniMidiNote {
        start_norm: 0.72,
        len_norm: 0.24,
        pitch_norm: 0.58,
    },
    MiniMidiNote {
        start_norm: 0.72,
        len_norm: 0.24,
        pitch_norm: 0.86,
    },
];

struct ThemePreviewCardSpec<'a> {
    active: bool,
    hovered: bool,
    title: &'a str,
    subtitle: &'a str,
    eff_theme: ThemeId,
    theme_pal: &'a Palette,
    theme_craft: &'a ThemeCraft,
    backdrop_img: Option<&'a purloom_ui_core::LoadedBackdropImage>,
}

fn paint_theme_preview_card(ctx: &mut PaintCtx<'_>, cr: Rect, spec: &ThemePreviewCardSpec<'_>) {
    let pal = ctx.palette;
    let active = spec.active;
    let hovered = spec.hovered;
    let title = spec.title;
    let subtitle = spec.subtitle;
    let eff_theme = spec.eff_theme;
    let theme_pal = spec.theme_pal;
    let theme_craft = spec.theme_craft;
    let backdrop_img = spec.backdrop_img;
    if active || hovered {
        ctx.cmds.push(Command::Shadow {
            rect: cr,
            radius: radius::CARD,
            blur: if active { 14.0 } else { 8.0 },
            spread: 0.0,
            offset: Point::new(0.0, 3.0),
            color: pal.shade_2,
        });
    }
    ctx.cmds.push(Command::RoundedRect {
        rect: cr,
        radii: [radius::CARD; 4],
        fill: theme_pal.sheet,
        border_width: if active { 2.0 } else { 1.0 },
        border_color: if active {
            pal.select
        } else if hovered {
            pal.line_strong
        } else {
            theme_pal.line
        },
    });

    let compact_card = cr.height < 84.0;
    let footer_h = if compact_card { 32.0 } else { 38.0 };
    let vp_rect = Rect::new(
        cr.x + 2.0,
        cr.y + 2.0,
        (cr.width - 4.0).max(20.0),
        (cr.height - footer_h - 2.0).max(32.0),
    );
    let vp_r = (radius::CARD - 2.0).max(2.0);
    ctx.cmds.push(Command::PushRoundedClip {
        rect: vp_rect,
        radius: vp_r,
    });

    // 1. Real live desk backdrop (ocean water / paper / moonlit / gradient wave / brushed metal / image)
    let img_ref = backdrop_img.map(|b| (&b.bitmap, b.fit, b.tint, b.grain));
    ctx.cmds.extend(theme_craft.desk_commands_with_image(
        vp_rect,
        theme_pal,
        0.0,
        AmbientMode::Static,
        None,
        img_ref,
    ));

    // 2. Miniature paper-on-desk DAW geometry (4px gutter, top bar strip, inspector, arranger + clips, device strip)
    let compact_vp = vp_rect.height < 52.0;
    let g = if compact_vp { 2.5 } else { 4.0 };
    let topbar_h = if compact_vp { 6.0 } else { 8.0 };
    let v_gap = if compact_vp { 2.0 } else { 3.0 };
    let topbar_r = Rect::new(
        vp_rect.x + g,
        vp_rect.y + g,
        vp_rect.width - g * 2.0,
        topbar_h,
    );
    if theme_craft.topbar_needs_backing {
        ctx.cmds.push(Command::RoundedRect {
            rect: topbar_r,
            radii: [3.0; 4],
            fill: theme_pal.sheet.with_alpha(0.92),
            border_width: 0.5,
            border_color: theme_pal.line.with_alpha(0.6),
        });
    }
    for (i, dot_c) in [theme_pal.play, theme_pal.run, theme_pal.record]
        .into_iter()
        .enumerate()
    {
        ctx.cmds.push(Command::Circle {
            center: Point::new(
                topbar_r.center().x - 8.0 + i as f32 * 8.0,
                topbar_r.center().y,
            ),
            radius: if compact_vp { 1.8 } else { 2.2 },
            color: dot_c,
        });
    }

    let workspace_top = topbar_r.bottom() + v_gap;
    let workspace_h = (vp_rect.bottom() - g - workspace_top).max(16.0);
    let insp_w = (vp_rect.width * 0.17).clamp(32.0, 52.0);
    let insp_r = Rect::new(vp_rect.x + g, workspace_top, insp_w, workspace_h);
    draw_sheet(
        insp_r,
        4.0,
        Some(theme_pal.sheet),
        theme_pal,
        theme_craft,
        ctx.cmds,
    );
    if insp_r.height >= 36.0 {
        let slot1 = Rect::new(insp_r.x + 5.0, insp_r.y + 6.0, insp_r.width - 10.0, 8.0);
        draw_well_crafted(
            slot1,
            2.5,
            Some(theme_pal.well),
            theme_pal,
            theme_craft,
            ctx.cmds,
        );
        let slot2 = Rect::new(
            insp_r.x + 5.0,
            slot1.bottom() + 4.0,
            insp_r.width - 10.0,
            8.0,
        );
        draw_well_crafted(
            slot2,
            2.5,
            Some(theme_pal.well),
            theme_pal,
            theme_craft,
            ctx.cmds,
        );
        ctx.cmds.push(Command::RoundedRect {
            rect: Rect::new(
                insp_r.x + 5.0,
                slot2.bottom() + 5.0,
                (insp_r.width - 14.0).max(8.0),
                5.0,
            ),
            radii: [2.5; 4],
            fill: theme_pal.primary,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
    }

    let main_x = insp_r.right() + g;
    let main_w = (vp_rect.right() - g - main_x).max(40.0);
    let dev_h = (workspace_h * 0.34).clamp(11.0, 26.0);
    let arr_h = (workspace_h - dev_h - v_gap).max(12.0);
    let arr_r = Rect::new(main_x, workspace_top, main_w, arr_h);
    let dev_r = Rect::new(main_x, arr_r.bottom() + v_gap, main_w, dev_h);

    let scenic_card = matches!(theme_craft.backdrop_variant, Some(3 | 4)) || backdrop_img.is_some();
    if scenic_card {
        let is_ocean = theme_craft.backdrop_variant == Some(3);
        ctx.cmds.push(Command::RoundedRect {
            rect: arr_r,
            radii: [4.0; 4],
            fill: if is_ocean {
                Color::rgba(0x0A, 0x38, 0x46, 0x16)
            } else {
                theme_pal.canvas.with_alpha(0.24)
            },
            border_width: 0.75,
            border_color: if is_ocean {
                Color::rgba(0xD8, 0xF5, 0xF8, 0x52)
            } else {
                theme_pal.line.with_alpha(0.65)
            },
        });
    } else {
        draw_sheet(
            arr_r,
            4.0,
            Some(theme_pal.canvas),
            theme_pal,
            theme_craft,
            ctx.cmds,
        );
    }
    let lane_pad = 3.0;
    let lane_h = ((arr_r.height - lane_pad * 3.0) * 0.5).max(8.0);
    let clip1_w = ((arr_r.width - lane_pad * 3.0) * 0.56).max(20.0);
    let clip2_w = ((arr_r.width - lane_pad * 3.0) * 0.58).max(20.0);
    let clip1_r = Rect::new(arr_r.x + lane_pad, arr_r.y + lane_pad, clip1_w, lane_h);
    let clip2_r = Rect::new(
        (arr_r.x + arr_r.width * 0.36).min(arr_r.right() - lane_pad - clip2_w),
        clip1_r.bottom() + lane_pad,
        clip2_w,
        lane_h,
    );

    {
        let mut mini_ctx =
            PaintCtx::with_palette(eff_theme, theme_pal, theme_craft, ctx.text, ctx.cmds);
        let audio_col = ClipHue::Orange.color(eff_theme);
        let midi_col = ClipHue::Teal.color(eff_theme);
        let audio_spec = ClipSpec::new("", audio_col, ClipContent::AudioWaveform(&MINI_WAVE_PEAKS));
        let mut midi_spec = ClipSpec::new("", midi_col, ClipContent::MidiNotes(&MINI_MIDI_NOTES));
        midi_spec.selected = true;
        draw_clip(&mut mini_ctx, clip1_r, &audio_spec);
        draw_clip(&mut mini_ctx, clip2_r, &midi_spec);
    }

    let ph_x = arr_r.x + arr_r.width * 0.48;
    ctx.cmds.push(Command::Line {
        from: Point::new(ph_x, arr_r.y + 2.0),
        to: Point::new(ph_x, arr_r.bottom() - 2.0),
        width: 1.5,
        color: if theme_craft.backdrop_variant == Some(3) {
            Color::rgb(0xF6, 0xD5, 0x6E)
        } else {
            theme_pal.playhead
        },
    });

    // Bottom miniature device dock with real craft-rendered knobs & well scope
    draw_sheet(
        dev_r,
        4.0,
        Some(theme_pal.sheet),
        theme_pal,
        theme_craft,
        ctx.cmds,
    );
    {
        let mut mini_ctx =
            PaintCtx::with_palette(eff_theme, theme_pal, theme_craft, ctx.text, ctx.cmds);
        let knob_sz = (dev_r.height - 3.0).clamp(8.0, 20.0);
        let knob_vals = [0.68_f32, 0.38, 0.82];
        let knob_cols = [
            ClipHue::Orange.color(eff_theme),
            ClipHue::Teal.color(eff_theme),
            theme_pal.select,
        ];
        for (k_idx, (&kv, &kc)) in knob_vals.iter().zip(knob_cols.iter()).enumerate() {
            let kx = dev_r.x + 6.0 + k_idx as f32 * (knob_sz + 5.0);
            if kx + knob_sz <= dev_r.right() - 28.0 {
                let kr = Rect::new(kx, dev_r.center().y - knob_sz * 0.5, knob_sz, knob_sz);
                let spec = KnobSpec::new(kv, kc).style(KnobStyle::Mini);
                draw_knob(&mut mini_ctx, kr, &spec, WidgetState::NORMAL);
            }
        }
    }
    let scope_x = dev_r.x + (dev_r.width * 0.58).max(74.0);
    if dev_r.right() - scope_x >= 26.0 {
        let scope_pad_y = if dev_r.height < 16.0 { 2.0 } else { 4.0 };
        let scope_r = Rect::new(
            scope_x,
            dev_r.y + scope_pad_y,
            dev_r.right() - scope_x - 5.0,
            (dev_r.height - scope_pad_y * 2.0).max(6.0),
        );
        draw_well_crafted(
            scope_r,
            3.0,
            Some(theme_pal.well),
            theme_pal,
            theme_craft,
            ctx.cmds,
        );
    }

    ctx.cmds.push(Command::PopClip);

    // Subtle hairline between viewport and card footer
    ctx.cmds.push(Command::Line {
        from: Point::new(cr.x + 1.0, vp_rect.bottom()),
        to: Point::new(cr.right() - 1.0, vp_rect.bottom()),
        width: 1.0,
        color: theme_pal.line.with_alpha(0.75),
    });

    // Lower card footer: Title, Craft/Material Subtitle, Active badge or swatches
    let foot_x = cr.x + 10.0;
    let right_badge_w = if active { 54.0 } else { 36.0 };
    let text_w = (cr.width - 24.0 - right_badge_w).max(40.0);
    let (title_y, title_h, sub_y, sub_h, badge_y, badge_h, swatch_y) = if compact_card {
        (
            vp_rect.bottom() + 2.0,
            15.0,
            vp_rect.bottom() + 16.0,
            13.0,
            vp_rect.bottom() + 6.0,
            18.0,
            vp_rect.bottom() + 12.0,
        )
    } else {
        (
            vp_rect.bottom() + 3.0,
            16.0,
            vp_rect.bottom() + 19.0,
            14.0,
            vp_rect.bottom() + 9.0,
            20.0,
            vp_rect.bottom() + 15.0,
        )
    };
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_12,
        Rect::new(foot_x, title_y, text_w, title_h),
        TextAlign::Start,
        theme_pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        subtitle,
        &type_scale::CAPTION_10,
        Rect::new(foot_x, sub_y, text_w, sub_h),
        TextAlign::Start,
        theme_pal.muted,
        ctx.cmds,
    );
    if active {
        let badge_r = Rect::new(cr.right() - 60.0, badge_y, 50.0, badge_h);
        ctx.cmds.push(Command::RoundedRect {
            rect: badge_r,
            radii: [badge_h * 0.5; 4],
            fill: theme_pal.select,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        let badge_fg =
            if purloom_widgets::best_header_text_color(theme_pal.select, theme_pal.sheet, 1.0)
                == Color::rgb(0x14, 0x18, 0x1E)
            {
                Color::rgb(0x14, 0x18, 0x1E)
            } else {
                Color::rgb(0xFB, 0xFA, 0xF7)
            };
        ctx.text.draw_label(
            "使用中",
            &type_scale::CAPTION_10.with_weight(600),
            badge_r,
            TextAlign::Center,
            badge_fg,
            ctx.cmds,
        );
    } else {
        for (s_idx, sw) in [theme_pal.desk, theme_pal.primary, theme_pal.select]
            .into_iter()
            .enumerate()
        {
            let sr = Rect::new(cr.right() - 40.0 + s_idx as f32 * 11.0, swatch_y, 8.0, 8.0);
            ctx.cmds.push(Command::RoundedRect {
                rect: sr,
                radii: [2.5; 4],
                fill: sw,
                border_width: 0.75,
                border_color: theme_pal.line_strong,
            });
        }
    }
}

fn paint_theme_tab(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    vm: &SettingsDialogVm,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    let active_craft_resolved = ws
        .craft_override
        .unwrap_or_else(|| ws.active_craft().control_craft);
    let active_header_badge = format!(
        "当前：{} · {}",
        ws.active_theme_name(),
        craft_display_label(active_craft_resolved)
    );
    ctx.text.draw_label(
        "主题与材质",
        &type_scale::LABEL_13.with_weight(600),
        Rect::new(
            layout.body.x,
            layout.body.y,
            (layout.body.width * 0.55).max(120.0),
            22.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &active_header_badge,
        &type_scale::SMALL_10_5,
        Rect::new(
            layout.body.x + layout.body.width * 0.55,
            layout.body.y,
            (layout.body.width * 0.45).max(80.0),
            22.0,
        ),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );

    let active_custom_id = ws
        .custom_theme_pack
        .as_ref()
        .map(|p| p.id.as_str())
        .or(vm.custom_theme_id.as_deref());
    let has_custom_override = ws.custom_palette.is_some() || ws.custom_theme_pack.is_some();

    for (idx, (kind, cr)) in layout.theme_cards.iter().enumerate() {
        let wid = ID_SETTINGS_THEME_CARD_BASE.child(idx as u64);
        let hovered = input.hovered() == Some(wid);
        match kind {
            ThemeCardKind::BuiltIn(tid) => {
                let is_builtin_active =
                    !has_custom_override && (ws.theme == *tid || vm.active_theme == *tid);
                let theme_pal = tid.palette();
                let theme_craft = ThemeCraft::for_theme(*tid);
                paint_theme_preview_card(
                    ctx,
                    *cr,
                    &ThemePreviewCardSpec {
                        active: is_builtin_active,
                        hovered,
                        title: tid.name(),
                        subtitle: theme_builtin_subtitle(*tid),
                        eff_theme: *tid,
                        theme_pal,
                        theme_craft: &theme_craft,
                        backdrop_img: None,
                    },
                );
            }
            ThemeCardKind::Curated(curated) => {
                let loaded = curated.load();
                let active = active_custom_id == Some(curated.id());
                let eff_theme = loaded.effective_theme_id();
                paint_theme_preview_card(
                    ctx,
                    *cr,
                    &ThemePreviewCardSpec {
                        active,
                        hovered,
                        title: curated.title(),
                        subtitle: curated.subtitle(),
                        eff_theme,
                        theme_pal: &loaded.palette,
                        theme_craft: &loaded.craft,
                        backdrop_img: loaded.backdrop_image.as_ref(),
                    },
                );
            }
            ThemeCardKind::CustomActive(custom_name) => {
                let theme_pal = ws.active_palette();
                let theme_craft = ws.active_craft();
                let sub = format!(
                    "自定义 · {}",
                    craft_display_label(theme_craft.control_craft)
                );
                paint_theme_preview_card(
                    ctx,
                    *cr,
                    &ThemePreviewCardSpec {
                        active: true,
                        hovered,
                        title: custom_name,
                        subtitle: &sub,
                        eff_theme: ws.theme,
                        theme_pal: &theme_pal,
                        theme_craft: &theme_craft,
                        backdrop_img: ws.custom_backdrop_image.as_ref(),
                    },
                );
            }
        }
    }

    let Some((_, first_craft_r)) = layout.craft_buttons.first() else {
        return;
    };
    let compact_w = layout.body.width < 760.0;
    let compact_h = layout.body.height < 520.0 || (compact_w && layout.body.height < 560.0);
    let deck_heading_h = if compact_h { 18.0 } else { 22.0 };
    let craft_h = if compact_h { 34.0 } else { 52.0 };
    let row_h = if compact_h { 34.0 } else { 48.0 };
    let btn_y_off = (row_h - 26.0) * 0.5;
    let deck_heading_y = if compact_h {
        first_craft_r.y - (craft_h - 26.0) * 0.5 - deck_heading_h
    } else {
        first_craft_r.y - deck_heading_h
    };
    ctx.text.draw_label(
        "工艺质感、背景着色器与主题包",
        &type_scale::LABEL_12,
        Rect::new(layout.body.x, deck_heading_y, layout.body.width, 18.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );

    let current_craft_override = ws.craft_override.or(vm.control_craft);
    if compact_h {
        let row1_y = first_craft_r.y - (craft_h - 26.0) * 0.5;
        let row1 = Rect::new(layout.body.x, row1_y, layout.body.width, craft_h);
        paint_setting_row_frame(ctx, row1);
        paint_row_labels(
            ctx,
            row1,
            "控件材质",
            "旋钮与推子的表面质感",
            first_craft_r.x,
        );
        for (idx, &(craft_opt, br)) in layout.craft_buttons.iter().enumerate() {
            let lbl = CRAFT_OPTIONS[idx].1;
            draw_pill_button(
                ctx,
                br,
                Some(lbl),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_CRAFT_BASE.child(idx as u64), input)
                    .active(current_craft_override == craft_opt),
            );
        }
    } else {
        let craft_subs = ["跟随主题", "釉面陶瓷", "活版凹压", "通透磨砂", "阳极拉丝"];
        let craft_dots = [
            pal.select,
            Color::rgb(0xE8, 0xDF, 0xD2),
            Color::rgb(0x9E, 0x8C, 0x76),
            Color::rgb(0x74, 0xB8, 0xC8),
            Color::rgb(0x88, 0x92, 0xA2),
        ];
        for (idx, &(craft_opt, br)) in layout.craft_buttons.iter().enumerate() {
            let wid = ID_SETTINGS_CRAFT_BASE.child(idx as u64);
            let active = current_craft_override == craft_opt;
            let hovered = input.hovered() == Some(wid);
            draw_settings_card(ctx, br, active);
            if hovered && !active {
                ctx.cmds.push(Command::RoundedRect {
                    rect: br,
                    radii: [10.0; 4],
                    fill: pal.select.with_alpha(0.06),
                    border_width: 1.0,
                    border_color: pal.line_strong,
                });
            }
            let dot_r = Rect::new(br.x + 10.5, br.center().y - 7.5, 15.0, 15.0);
            ctx.cmds.push(Command::RoundedRect {
                rect: dot_r,
                radii: [7.5; 4],
                fill: craft_dots[idx],
                border_width: 1.0,
                border_color: if active { pal.select } else { pal.line_strong },
            });
            let lbl = CRAFT_OPTIONS[idx].1;
            ctx.text.draw_label(
                lbl,
                &type_scale::LABEL_12.with_weight(600),
                Rect::new(br.x + 32.0, br.y + 9.0, (br.width - 40.0).max(24.0), 16.0),
                TextAlign::Start,
                if active { pal.select } else { pal.ink },
                ctx.cmds,
            );
            ctx.text.draw_label(
                craft_subs[idx],
                &type_scale::CAPTION_10,
                Rect::new(br.x + 32.0, br.y + 27.0, (br.width - 40.0).max(24.0), 14.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
        }
    }

    let ambient_lbl = match vm.ambient_mode {
        AmbientMode::Off => "关闭",
        AmbientMode::Static => "静止",
        AmbientMode::Calm => "轻动",
    };
    let active_bp = active_backdrop_preset(ws);
    let bp_sub = if ws.custom_backdrop_image.is_some() {
        "已使用自定义图片"
    } else {
        "程序生成或自定义图片"
    };
    let custom_sub = if let Some(custom_name) = ws.custom_theme_name.as_deref() {
        format!("当前：{custom_name}")
    } else {
        "保存当前配置或导入 JSON".to_owned()
    };

    if compact_w {
        if let (Some((_, first_bp)), Some(img_r)) =
            (layout.backdrop_presets.first(), layout.backdrop_image_btn)
        {
            let row2_y = first_bp.y - btn_y_off;
            let row2 = Rect::new(layout.body.x, row2_y, layout.body.width, row_h);
            paint_setting_row_frame(ctx, row2);
            paint_row_labels(ctx, row2, "背景", bp_sub, first_bp.x);
            for (idx, &(kind, br)) in layout.backdrop_presets.iter().enumerate() {
                draw_pill_button(
                    ctx,
                    br,
                    Some(kind.label()),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(
                        ID_SETTINGS_BACKDROP_PRESET_BASE.child(idx as u64),
                        input,
                    )
                    .active(active_bp == Some(kind)),
                );
            }
            draw_pill_button(
                ctx,
                img_r,
                Some("选择图片…"),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_THEME_BACKDROP_IMAGE, input)
                    .active(ws.custom_backdrop_image.is_some()),
            );
        }

        if let (Some(ir), Some(cr)) = (layout.theme_import_btn, layout.theme_create_btn) {
            let row3_y = ir.y - btn_y_off;
            let row3 = Rect::new(layout.body.x, row3_y, layout.body.width, row_h);
            paint_setting_row_frame(ctx, row3);
            paint_row_labels(ctx, row3, "自定义主题", &custom_sub, ir.x);
            draw_pill_button(
                ctx,
                ir,
                Some("导入 JSON"),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_THEME_IMPORT_JSON, input),
            );
            draw_pill_button(
                ctx,
                cr,
                Some("从当前主题创建"),
                None,
                PillVariant::Primary,
                WidgetState::from_input(ID_SETTINGS_THEME_CREATE_FROM_CURRENT, input),
            );
        }

        if let (Some(ar), Some(rm_r), Some(rt_r)) = (
            layout.ambient_chip,
            layout.reduced_motion_toggle,
            layout.reduce_transparency_toggle,
        ) {
            let row4_y = ar.y - btn_y_off;
            let third_gap = 8.0;
            let third_w = ((layout.body.width - third_gap * 2.0) / 3.0).floor();
            let last_w = (layout.body.width - 2.0 * (third_w + third_gap)).max(third_w);

            let amb_box = Rect::new(layout.body.x, row4_y, third_w, row_h);
            paint_setting_row_frame(ctx, amb_box);
            ctx.text.draw_label(
                "背景动态",
                &type_scale::LABEL_12,
                Rect::new(
                    amb_box.x + 10.0,
                    amb_box.y,
                    (ar.x - amb_box.x - 14.0).max(20.0),
                    amb_box.height,
                ),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_select_chip(
                ctx,
                ar,
                ambient_lbl,
                WidgetState::from_input(ID_SETTINGS_AMBIENT_MODE, input),
            );

            let rm_box = Rect::new(layout.body.x + third_w + third_gap, row4_y, third_w, row_h);
            paint_setting_row_frame(ctx, rm_box);
            ctx.text.draw_label(
                "减少动态效果",
                &type_scale::LABEL_12,
                Rect::new(
                    rm_box.x + 10.0,
                    rm_box.y,
                    (rm_r.x - rm_box.x - 14.0).max(20.0),
                    rm_box.height,
                ),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_toggle_switch(
                ctx,
                rm_r,
                if vm.reduced_motion { 1.0 } else { 0.0 },
                Some(pal.select),
                WidgetState::from_input(ID_SETTINGS_REDUCED_MOTION, input),
            );

            let rt_box = Rect::new(rm_box.right() + third_gap, row4_y, last_w, row_h);
            paint_setting_row_frame(ctx, rt_box);
            ctx.text.draw_label(
                "浮窗不透明",
                &type_scale::LABEL_12,
                Rect::new(
                    rt_box.x + 10.0,
                    rt_box.y,
                    (rt_r.x - rt_box.x - 14.0).max(20.0),
                    rt_box.height,
                ),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_toggle_switch(
                ctx,
                rt_r,
                if vm.reduce_transparency { 1.0 } else { 0.0 },
                Some(pal.select),
                WidgetState::from_input(ID_SETTINGS_REDUCE_TRANSPARENCY, input),
            );
        }
    } else {
        // Row 2: Backdrop (left) + Ambient Mode (right)
        let split_gap = 10.0;
        let left_w = ((layout.body.width - split_gap) * 0.57).floor();
        let right_x = layout.body.x + left_w + split_gap;
        let right_w = (layout.body.width - left_w - split_gap).max(160.0);
        if let (Some((_, first_bp)), Some(img_r), Some(ar)) = (
            layout.backdrop_presets.first(),
            layout.backdrop_image_btn,
            layout.ambient_chip,
        ) {
            let row2_y = first_bp.y - btn_y_off;
            let row2_left = Rect::new(layout.body.x, row2_y, left_w, row_h);
            paint_setting_row_frame(ctx, row2_left);
            paint_row_labels(ctx, row2_left, "背景", bp_sub, first_bp.x);
            for (idx, &(kind, br)) in layout.backdrop_presets.iter().enumerate() {
                draw_pill_button(
                    ctx,
                    br,
                    Some(kind.label()),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(
                        ID_SETTINGS_BACKDROP_PRESET_BASE.child(idx as u64),
                        input,
                    )
                    .active(active_bp == Some(kind)),
                );
            }
            draw_pill_button(
                ctx,
                img_r,
                Some("选择图片…"),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_THEME_BACKDROP_IMAGE, input)
                    .active(ws.custom_backdrop_image.is_some()),
            );

            let row2_right = Rect::new(right_x, row2_y, right_w, row_h);
            paint_setting_row_frame(ctx, row2_right);
            paint_row_labels(ctx, row2_right, "动态背景", "轻柔波动或静止", ar.x);
            draw_select_chip(
                ctx,
                ar,
                ambient_lbl,
                WidgetState::from_input(ID_SETTINGS_AMBIENT_MODE, input),
            );
        }

        // Row 3: Custom Theme Pack Actions (left) + Reduce Motion & Opaque Floats (right)
        if let (Some(ir), Some(cr)) = (layout.theme_import_btn, layout.theme_create_btn) {
            let row3_y = ir.y - btn_y_off;
            let row3_left = Rect::new(layout.body.x, row3_y, left_w, row_h);
            paint_setting_row_frame(ctx, row3_left);
            paint_row_labels(ctx, row3_left, "自定义主题", &custom_sub, ir.x);
            draw_pill_button(
                ctx,
                ir,
                Some("导入 JSON"),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_SETTINGS_THEME_IMPORT_JSON, input),
            );
            draw_pill_button(
                ctx,
                cr,
                Some("从当前主题创建"),
                None,
                PillVariant::Primary,
                WidgetState::from_input(ID_SETTINGS_THEME_CREATE_FROM_CURRENT, input),
            );

            let mini_gap = 10.0;
            let mini_w = ((right_w - mini_gap) * 0.5).floor();
            if let Some(rm_r) = layout.reduced_motion_toggle {
                let rm_box = Rect::new(right_x, row3_y, mini_w, row_h);
                paint_setting_row_frame(ctx, rm_box);
                ctx.text.draw_label(
                    "减少动态效果",
                    &type_scale::LABEL_12,
                    Rect::new(
                        rm_box.x + 10.0,
                        rm_box.y,
                        (rm_r.x - rm_box.x - 16.0).max(20.0),
                        rm_box.height,
                    ),
                    TextAlign::Start,
                    pal.ink,
                    ctx.cmds,
                );
                draw_toggle_switch(
                    ctx,
                    rm_r,
                    if vm.reduced_motion { 1.0 } else { 0.0 },
                    Some(pal.select),
                    WidgetState::from_input(ID_SETTINGS_REDUCED_MOTION, input),
                );
            }
            if let Some(rt_r) = layout.reduce_transparency_toggle {
                let rt_box = Rect::new(
                    right_x + mini_w + mini_gap,
                    row3_y,
                    (right_w - mini_w - mini_gap).max(80.0),
                    row_h,
                );
                paint_setting_row_frame(ctx, rt_box);
                ctx.text.draw_label(
                    "浮窗不透明",
                    &type_scale::LABEL_12,
                    Rect::new(
                        rt_box.x + 10.0,
                        rt_box.y,
                        (rt_r.x - rt_box.x - 16.0).max(20.0),
                        rt_box.height,
                    ),
                    TextAlign::Start,
                    pal.ink,
                    ctx.cmds,
                );
                draw_toggle_switch(
                    ctx,
                    rt_r,
                    if vm.reduce_transparency { 1.0 } else { 0.0 },
                    Some(pal.select),
                    WidgetState::from_input(ID_SETTINGS_REDUCE_TRANSPARENCY, input),
                );
            }
        }
    }
}

fn paint_selected_insert(
    ctx: &mut PaintCtx<'_>,
    layout: &SelectedInsertLayout,
    selected: &SelectedInsertVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    let r = layout.rect;
    draw_settings_card(ctx, r, false);
    let track_width = (layout.info_width * 0.5).min(180.0);
    ctx.text.draw_label(
        &format!("选中轨 · {}", selected.track_name),
        &type_scale::LABEL_12.with_weight(600),
        Rect::new(r.x + 12.0, r.y + 7.0, track_width, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &selected.plugin_name,
        &type_scale::LABEL_12,
        Rect::new(
            r.x + 20.0 + track_width,
            r.y + 7.0,
            layout.info_width - track_width - 8.0,
            18.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let status = if let Some(conflict) = &selected.conflict {
        ctx.text.draw_label(
            &format!("临时插件 · {}", conflict.live_name),
            &type_scale::LABEL_12.with_weight(600),
            Rect::new(r.x + 12.0, r.y + 46.0, layout.info_width, 18.0),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        "音色冲突 · 断开会丢失临时设置"
    } else if selected.busy {
        "正在处理插件状态…"
    } else if selected.saved && !selected.connected {
        "未连接 · 请先扫描本机插件 · 移除可撤销"
    } else if selected.saved {
        "已连接 · 移除记录可撤销，不卸载插件"
    } else if selected.connected && selected.can_snapshot {
        "仅本次可用 · 保存插件状态后请保存工程"
    } else {
        "当前插件无法保存状态"
    };
    ctx.text.draw_label(
        status,
        &type_scale::CAPTION_10,
        Rect::new(r.x + 12.0, r.y + 27.0, layout.info_width, 16.0),
        TextAlign::Start,
        if selected.conflict.is_some() {
            pal.record
        } else {
            pal.muted
        },
        ctx.cmds,
    );
    let labels = if selected.conflict.is_some() {
        if layout.confirming {
            [
                ("取消", PillVariant::Neutral),
                ("确认断开", PillVariant::Tinted(pal.record)),
            ]
        } else {
            [
                ("断开临时插件", PillVariant::Neutral),
                ("", PillVariant::Neutral),
            ]
        }
    } else {
        let primary = if selected.connected {
            "保存插件状态"
        } else {
            "重新连接"
        };
        [
            (primary, PillVariant::Primary),
            ("移除保存记录", PillVariant::Neutral),
        ]
    };
    for (button, (label, variant)) in layout.buttons.iter().zip(labels) {
        if let Some((id, rect)) = *button {
            draw_pill_button(
                ctx,
                rect,
                Some(label),
                None,
                variant,
                WidgetState::from_input(id, input).disabled(layout.disabled),
            );
        }
    }
}

fn paint_extensions_tab(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    vm: &SettingsDialogVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    let mut y = layout.body.y;
    if let (Some(row), Some(selected)) = (&layout.selected_insert, &vm.selected_insert) {
        paint_selected_insert(ctx, row, selected, input);
        y = row.rect.bottom() + 10.0;
    }
    let hero_r = Rect::new(layout.body.x, y, layout.body.width, 66.0);
    draw_settings_card(ctx, hero_r, false);
    let summary_text = vm
        .clap_scan_summary
        .as_deref()
        .unwrap_or("扫描后可查找工程里保存的插件");
    let right_limit = layout
        .add_plugin_folder
        .map_or(hero_r.right() - 12.0, |r| r.x - 10.0);
    ctx.text.draw_label(
        "VST3 / CLAP 插件",
        &type_scale::LABEL_13.with_weight(600),
        Rect::new(
            hero_r.x + 14.0,
            hero_r.y + 8.0,
            (right_limit - hero_r.x - 16.0).max(0.0),
            18.0,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let summary_x = layout
        .clap_default_paths_toggle
        .map_or(hero_r.x + 12.0, |r| r.right() + 6.0);
    ctx.text.draw_label(
        summary_text,
        &type_scale::CAPTION_10,
        Rect::new(
            summary_x,
            hero_r.y + 39.0,
            (hero_r.right() - summary_x - 12.0).max(0.0),
            16.0,
        ),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    if let Some(def_r) = layout.clap_default_paths_toggle {
        purloom_widgets::draw_checkbox(
            ctx,
            def_r,
            vm.include_default_clap_paths,
            Some("包含系统默认目录"),
            WidgetState::from_input(ID_SETTINGS_CLAP_DEFAULT_PATHS, input)
                .disabled(vm.plugin_controls_busy()),
        );
    }
    if let Some(r) = layout.add_plugin_folder {
        draw_pill_button(
            ctx,
            r,
            Some("添加目录"),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_SETTINGS_ADD_FOLDER, input)
                .disabled(vm.plugin_controls_busy()),
        );
    }
    if let Some(rescan_r) = layout.clap_rescan_btn {
        draw_pill_button(
            ctx,
            rescan_r,
            Some(if vm.scan_pending {
                "扫描中…"
            } else {
                "重新扫描"
            }),
            Some(Icon::Search),
            PillVariant::Primary,
            WidgetState::from_input(ID_SETTINGS_CLAP_RESCAN, input)
                .disabled(vm.plugin_controls_busy()),
        );
    }
    y += 76.0;

    if let Some(folder) = &layout.folder {
        let r = folder.rect;
        draw_well(r, radius::CONTROL, Some(pal.sheet), pal, ctx.cmds);
        let controls = folder.controls(vm.plugin_controls_busy());
        let label_w = (controls[0].1.x - r.x - 16.).max(0.);
        let leaf = folder
            .path
            .rsplit(['/', '\\'])
            .find(|s| !s.is_empty())
            .unwrap_or("");
        let caption = if label_w < 100. {
            format!("{} / {}", folder.index + 1, folder.count)
        } else {
            format!("目录 {} / {} · {leaf}", folder.index + 1, folder.count)
        };
        ctx.text.draw_label(
            &caption,
            &type_scale::LABEL_12,
            Rect::new(r.x + 10., r.y + 4., label_w, 24.),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        let path = fit_middle(&folder.path, r.width - 20., &mut |text| {
            ctx.text.measure(text, &type_scale::MONO_10_5).0
        });
        ctx.text.draw_label(
            &path,
            &type_scale::MONO_10_5,
            Rect::new(r.x + 10., r.y + 30., r.width - 20., 20.),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        for (id, button, label, enabled) in controls {
            draw_pill_button(
                ctx,
                button,
                Some(label),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(id, input).disabled(!enabled),
            );
        }
        y = folder.rect.bottom() + 8.;
    }

    if layout.clap_rows.is_empty() {
        let empty_r = Rect::new(layout.body.x, y + 12.0, layout.body.width, 32.0);
        let label = if vm.scan_pending {
            "扫描完成后，插件会显示在这里。"
        } else if vm.clap_plugins.is_empty() {
            if !vm.include_default_clap_paths && vm.clap_search_paths.is_empty() {
                "点「添加目录」或勾选「包含系统默认目录」，再重新扫描。"
            } else if vm.clap_scan_summary.is_none() {
                "点「重新扫描」查找已安装的 VST3 和 CLAP 插件。"
            } else {
                "未列出插件。请检查安装目录和读取权限后再试。"
            }
        } else {
            "窗口过小，请放大窗口查看插件。"
        };
        ctx.text.draw_label(
            label,
            &type_scale::BODY_12,
            empty_r,
            TextAlign::Center,
            pal.muted,
            ctx.cmds,
        );
        return;
    }

    for r_lay in &layout.clap_rows {
        let Some(plugin) = vm.clap_plugins.get(r_lay.index) else {
            continue;
        };
        draw_settings_card(ctx, r_lay.row_rect, false);
        let (badge_col, status_txt) = if matches!(r_lay.action_kind, ClapRowAction::Insert(_)) {
            let target = vm
                .insert_target_name
                .as_deref()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or("选中轨");
            (pal.run, format!("目标轨 · {target}"))
        } else {
            plugin.status_label(pal)
        };
        ctx.cmds.push(Command::Circle {
            center: Point::new(r_lay.row_rect.x + 14.0, r_lay.row_rect.y + 18.0),
            radius: 3.5,
            color: badge_col,
        });
        let right_edge = r_lay
            .action_rect
            .map_or(r_lay.row_rect.right() - 10.0, |a| a.x - 10.0);
        let info_w = (right_edge - r_lay.row_rect.x - 28.0).max(40.0);
        let kind = if plugin.is_vst3 { "VST3" } else { "CLAP" };
        let mut title = format!("{kind} · {}", plugin.name);
        if !plugin.vendor.is_empty() {
            title.push_str(" · ");
            title.push_str(&plugin.vendor);
        }
        ctx.text.draw_label(
            &title,
            &type_scale::LABEL_12.with_weight(600),
            Rect::new(
                r_lay.row_rect.x + 24.0,
                r_lay.row_rect.y + 8.0,
                info_w,
                18.0,
            ),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        ctx.text.draw_label(
            &status_txt,
            &type_scale::CAPTION_10,
            Rect::new(
                r_lay.row_rect.x + 24.0,
                r_lay.row_rect.y + 28.0,
                info_w,
                16.0,
            ),
            TextAlign::Start,
            badge_col,
            ctx.cmds,
        );
        if let Some(ar) = r_lay.action_rect {
            match r_lay.action_kind {
                ClapRowAction::Insert(ticket) => draw_pill_button(
                    ctx,
                    ar,
                    Some("插入此轨"),
                    None,
                    PillVariant::Primary,
                    WidgetState::from_input(ticket.button(r_lay.index), input),
                ),
                ClapRowAction::ReloadWorker(_) => draw_pill_button(
                    ctx,
                    ar,
                    Some("重新加载"),
                    None,
                    PillVariant::Tinted(pal.record),
                    WidgetState::from_input(
                        ID_SETTINGS_CLAP_RELOAD_BASE.child(r_lay.index as u64),
                        input,
                    )
                    .disabled(vm.plugin_controls_busy()),
                ),
                ClapRowAction::Unquarantine(_) => draw_pill_button(
                    ctx,
                    ar,
                    Some("解除隔离"),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(
                        ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(r_lay.index as u64),
                        input,
                    )
                    .disabled(vm.plugin_controls_busy()),
                ),
                ClapRowAction::None => {}
            }
        }
    }
}

/// Computes layout for the crash recovery startup modal (recover or discard the last session).
pub fn layout_crash_recovery_modal(
    win: Rect,
    vm: &CrashRecoveryPromptVm,
) -> CrashRecoveryModalLayout {
    let w = (win.width - 48.0)
        .clamp(360.0, 500.0)
        .min(win.width.max(300.0));
    let h = 232.0_f32.min((win.height - 32.0).max(180.0));
    let rect = Rect::new(win.center().x - w * 0.5, win.center().y - h * 0.5, w, h);
    let pad = 18.0;
    let header = Rect::new(rect.x + pad, rect.y + 14.0, rect.width - pad * 2.0, 26.0);
    let btn_y = rect.bottom() - 42.0;
    let recover_btn = vm
        .corrupted_reason
        .is_none()
        .then(|| Rect::new(rect.right() - pad - 154.0, btn_y, 154.0, 28.0));
    let discard_x = recover_btn.map_or(rect.right() - pad - 132.0, |r| r.x - 140.0);
    let discard_btn = Rect::new(discard_x, btn_y, 132.0, 28.0);
    let body = Rect::new(
        rect.x + pad,
        header.bottom() + 10.0,
        rect.width - pad * 2.0,
        (btn_y - header.bottom() - 20.0).max(48.0),
    );
    CrashRecoveryModalLayout {
        win,
        rect,
        header,
        body,
        recover_btn,
        discard_btn,
    }
}

pub fn sync_crash_recovery_overlay(overlays: &mut OverlayStack, layout: &CrashRecoveryModalLayout) {
    overlays.open(
        OverlayEntry::new(OVL_CRASH_RECOVERY_MODAL, ZLayer::Modal, layout.rect)
            .dismiss(Dismiss::PINNED),
    );
}

pub fn register_crash_recovery_hits(layout: &CrashRecoveryModalLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_RECOVERY_BG, layout.win, Sense::CLICK).layer(ZLayer::Modal));
    if let Some(rr) = layout.recover_btn {
        hits.add(
            HitRegion::new(ID_RECOVERY_RECOVER, rr, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Modal)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.add(
        HitRegion::new(
            ID_RECOVERY_DISCARD,
            layout.discard_btn,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Modal)
        .cursor(CursorIcon::Pointer),
    );
}

pub fn handle_crash_recovery_click(id: WidgetId) -> Option<SettingsUiAction> {
    if id == ID_RECOVERY_RECOVER {
        Some(SettingsUiAction::RecoverLastSession)
    } else if id == ID_RECOVERY_DISCARD {
        Some(SettingsUiAction::DiscardRecovery)
    } else {
        None
    }
}

struct CrashRecoveryTexts {
    title: &'static str,
    project_label: &'static str,
    project_name: String,
    project_revision: String,
    detail: String,
    discard: &'static str,
    recover: &'static str,
}

fn crash_recovery_texts(vm: &CrashRecoveryPromptVm) -> CrashRecoveryTexts {
    let (title, detail) = match &vm.corrupted_reason {
        Some(reason) => ("崩溃恢复检查点已损坏", format!("完整性校验失败：{reason}")),
        None => (
            "要恢复未保存的更改吗？",
            format!(
                "检查点：{}（{}），已通过 BLAKE3 校验",
                vm.checkpoint_file, vm.timestamp_label
            ),
        ),
    };
    CrashRecoveryTexts {
        title,
        project_label: "工程：",
        project_name: vm.project_title.clone(),
        project_revision: format!("  ·  修订 {}", vm.revision),
        detail,
        discard: "丢弃更改",
        recover: "恢复更改",
    }
}

fn fit_keeping_suffix(
    prefix: &str,
    name: &str,
    suffix: &str,
    width: f32,
    measure: &mut impl FnMut(&str) -> f32,
) -> String {
    let full = format!("{prefix}{name}{suffix}");
    if name.is_empty() || measure(&full) <= width {
        return full;
    }
    let starts: Vec<usize> = name.char_indices().map(|(at, _)| at).collect();
    let candidate = |kept: usize| {
        format!(
            "{prefix}{}{ELLIPSIS}{suffix}",
            name[..starts[kept]].trim_end()
        )
    };
    if measure(&candidate(0)) > width {
        return full;
    }
    let (mut fits, mut limit) = (0, starts.len() - 1);
    while fits < limit {
        let mid = (fits + limit).div_ceil(2);
        if measure(&candidate(mid)) <= width {
            fits = mid;
        } else {
            limit = mid - 1;
        }
    }
    candidate(fits)
}

fn fit_middle(text: &str, width: f32, measure: &mut impl FnMut(&str) -> f32) -> String {
    if measure(text) <= width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let candidate = |kept: usize| {
        let head = kept / 3;
        let tail = kept - head;
        let mut out: String = chars[..head].iter().collect();
        out.push_str(ELLIPSIS);
        out.extend(&chars[chars.len() - tail..]);
        out
    };
    let (mut fits, mut limit) = (0, chars.len().saturating_sub(1));
    while fits < limit {
        let mid = (fits + limit).div_ceil(2);
        if measure(&candidate(mid)) <= width {
            fits = mid;
        } else {
            limit = mid - 1;
        }
    }
    candidate(fits)
}

pub fn paint_crash_recovery_modal(
    ctx: &mut PaintCtx<'_>,
    layout: &CrashRecoveryModalLayout,
    vm: &CrashRecoveryPromptVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::Rect {
        rect: layout.win,
        radius: 0.0,
        color: pal.shade.with_alpha(0.42),
    });

    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        border_color: Some(if vm.corrupted_reason.is_some() {
            pal.record
        } else {
            pal.playhead
        }),
        opaque_over_glass: true,
        reduce_transparency: true,
        fill_override: Some(pal.raised),
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, pal, ctx.craft, ctx.cmds);

    let accent = if vm.corrupted_reason.is_some() {
        pal.record
    } else {
        pal.playhead
    };
    ctx.cmds.push(Command::Circle {
        center: Point::new(layout.header.x + 5.0, layout.header.center().y),
        radius: 4.5,
        color: accent,
    });
    let texts = crash_recovery_texts(vm);
    ctx.text.draw_label(
        texts.title,
        &type_scale::LABEL_13.with_weight(600),
        Rect::new(
            layout.header.x + 16.0,
            layout.header.y,
            (layout.header.width - 16.0).max(40.0),
            layout.header.height,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );

    draw_well(layout.body, radius::CARD, Some(pal.sheet), pal, ctx.cmds);
    let inner = layout.body.inflate_xy(-12.0, -10.0);
    let mut label_width = |text: &str| ctx.text.measure(text, &type_scale::LABEL_12).0;
    let project = fit_keeping_suffix(
        texts.project_label,
        &texts.project_name,
        &texts.project_revision,
        inner.width,
        &mut label_width,
    );
    ctx.text.draw_label(
        &project,
        &type_scale::LABEL_12,
        Rect::new(inner.x, inner.y, inner.width, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        &texts.detail,
        &type_scale::BODY_12,
        Rect::new(inner.x, inner.y + 24.0, inner.width, 20.0),
        TextAlign::Start,
        if vm.corrupted_reason.is_some() {
            pal.record
        } else {
            pal.sub
        },
        ctx.cmds,
    );
    let mut path_width = |text: &str| ctx.text.measure(text, &type_scale::MONO_10_5).0;
    let path = fit_middle(&vm.project_path, inner.width, &mut path_width);
    ctx.text.draw_label(
        &path,
        &type_scale::MONO_10_5,
        Rect::new(inner.x, inner.y + 50.0, inner.width, 16.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    draw_pill_button(
        ctx,
        layout.discard_btn,
        Some(texts.discard),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_RECOVERY_DISCARD, input),
    );
    if let Some(rr) = layout.recover_btn {
        draw_pill_button(
            ctx,
            rr,
            Some(texts.recover),
            None,
            PillVariant::Primary,
            WidgetState::from_input(ID_RECOVERY_RECOVER, input),
        );
    }
}

/// Computes layout for the inline CLAP Plugin Crash Banner (`Plugin X crashed — Reload | Bypass | Details`).
pub fn layout_clap_crash_banner(area: Rect, vm: &ClapCrashBannerVm) -> ClapCrashBannerLayout {
    let h = if vm.details_open { 74.0 } else { 34.0 };
    let rect = Rect::new(
        area.x + 8.0,
        area.y + 6.0,
        (area.width - 16.0).max(240.0),
        h,
    );
    let top_row_y = rect.y + 5.0;
    let dismiss_btn = Rect::new(rect.right() - 28.0, top_row_y, 22.0, 24.0);
    let details_btn = Rect::new(dismiss_btn.x - 70.0, top_row_y, 64.0, 24.0);
    let bypass_btn = Rect::new(details_btn.x - 70.0, top_row_y, 64.0, 24.0);
    let reload_btn = Rect::new(bypass_btn.x - 74.0, top_row_y, 68.0, 24.0);
    let details_rect = vm.details_open.then(|| {
        Rect::new(
            rect.x + 12.0,
            rect.y + 34.0,
            (rect.width - 24.0).max(40.0),
            32.0,
        )
    });
    ClapCrashBannerLayout {
        rect,
        reload_btn,
        bypass_btn,
        details_btn,
        dismiss_btn,
        details_rect,
    }
}

pub fn register_clap_crash_banner_hits(layout: &ClapCrashBannerLayout, hits: &mut HitStack) {
    let add = |id: WidgetId, r: Rect, hits: &mut HitStack| {
        hits.add(
            HitRegion::new(id, r, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Dock)
                .cursor(CursorIcon::Pointer),
        );
    };
    hits.add(HitRegion::new(ID_CLAP_BANNER_BG, layout.rect, Sense::CLICK).layer(ZLayer::Dock));
    add(ID_CLAP_BANNER_RELOAD, layout.reload_btn, hits);
    add(ID_CLAP_BANNER_BYPASS, layout.bypass_btn, hits);
    add(ID_CLAP_BANNER_DETAILS, layout.details_btn, hits);
    add(ID_CLAP_BANNER_DISMISS, layout.dismiss_btn, hits);
}

pub fn handle_clap_crash_banner_click(
    id: WidgetId,
    vm: &ClapCrashBannerVm,
) -> Option<SettingsUiAction> {
    if id == ID_CLAP_BANNER_RELOAD {
        Some(SettingsUiAction::CrashBannerReload(vm.slot_id))
    } else if id == ID_CLAP_BANNER_BYPASS {
        Some(SettingsUiAction::CrashBannerBypass(vm.slot_id))
    } else if id == ID_CLAP_BANNER_DETAILS {
        Some(SettingsUiAction::CrashBannerToggleDetails)
    } else if id == ID_CLAP_BANNER_DISMISS {
        Some(SettingsUiAction::CrashBannerDismiss)
    } else {
        None
    }
}

pub fn paint_clap_crash_banner(
    ctx: &mut PaintCtx<'_>,
    layout: &ClapCrashBannerLayout,
    vm: &ClapCrashBannerVm,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::RoundedRect {
        rect: layout.rect,
        radii: [radius::CARD; 4],
        fill: pal.sheet.mix(pal.record, 0.10),
        border_width: 1.0,
        border_color: pal.record.with_alpha(0.75),
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(layout.rect.x + 14.0, layout.rect.y + 17.0),
        radius: 4.0,
        color: pal.record,
    });
    let msg = format!("Plugin {} crashed —", vm.plugin_name);
    let msg_w = (layout.reload_btn.x - layout.rect.x - 32.0).max(40.0);
    ctx.text.draw_label(
        &msg,
        &type_scale::LABEL_12,
        Rect::new(layout.rect.x + 24.0, layout.rect.y + 5.0, msg_w, 24.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.reload_btn,
        Some("Reload"),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_CLAP_BANNER_RELOAD, input),
    );
    draw_pill_button(
        ctx,
        layout.bypass_btn,
        Some("Bypass"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_CLAP_BANNER_BYPASS, input).active(vm.auto_bypassed),
    );
    draw_pill_button(
        ctx,
        layout.details_btn,
        Some("Details"),
        None,
        PillVariant::Ghost,
        WidgetState::from_input(ID_CLAP_BANNER_DETAILS, input).active(vm.details_open),
    );
    draw_pill_button(
        ctx,
        layout.dismiss_btn,
        None,
        Some(Icon::Close),
        PillVariant::Ghost,
        WidgetState::from_input(ID_CLAP_BANNER_DISMISS, input),
    );

    if let Some(dr) = layout.details_rect {
        draw_well(dr, radius::CONTROL, Some(pal.raised), pal, ctx.cmds);
        let detail_txt = format!(
            "Slot {} · Gen {} · {} · {}",
            vm.slot_id,
            vm.generation,
            if vm.auto_bypassed {
                "Auto-bypassed cleanly"
            } else {
                "Active"
            },
            vm.fault_summary
        );
        ctx.text.draw_label(
            &detail_txt,
            &type_scale::MONO_10_5,
            dr.inflate_xy(-8.0, 0.0),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
    }
}

#[cfg(test)]
mod tests {
    use purloom_gfx::Backdrop;
    use purloom_ui_core::{TextEngine, ThemeCraft};

    use super::*;

    fn sample_vm() -> SettingsDialogVm {
        SettingsDialogVm {
            shortcuts: vec![
                ShortcutEntryVm {
                    action_id: "play_stop".to_owned(),
                    label: "Play / Stop".to_owned(),
                    group: "Transport".to_owned(),
                    scope: "Global".to_owned(),
                    binding: "Space".to_owned(),
                    customized: false,
                    conflict: None,
                },
                ShortcutEntryVm {
                    action_id: "quantize".to_owned(),
                    label: "Quantize Notes".to_owned(),
                    group: "MIDI".to_owned(),
                    scope: "Piano Roll".to_owned(),
                    binding: "Q".to_owned(),
                    customized: true,
                    conflict: None,
                },
            ]
            .into(),
            clap_search_paths: vec![r"C:\Program Files\Common Files\CLAP".to_owned()],
            clap_plugins: vec![
                ClapPluginEntryVm {
                    stable_id: "org.surge.synth".to_owned(),
                    insert: None,
                    is_vst3: false,
                    reconnect_from_saved: false,
                    name: "Surge XT".to_owned(),
                    vendor: "Surge Synth Team".to_owned(),
                    version: "1.3".to_owned(),
                    path: r"C:\Program Files\Common Files\CLAP\Surge XT.clap".to_owned(),
                    slot_id: Some(7),
                    status: ClapPluginStatusVm::Crashed {
                        slot_id: 7,
                        generation: 2,
                        detail: "Worker exit code -1073741819".to_owned(),
                    },
                },
                ClapPluginEntryVm {
                    stable_id: "org.bad.plugin".to_owned(),
                    insert: None,
                    is_vst3: false,
                    reconnect_from_saved: false,
                    name: "FaultyVerb".to_owned(),
                    vendor: "Unknown".to_owned(),
                    version: "0.9".to_owned(),
                    path: r"C:\CLAP\FaultyVerb.clap".to_owned(),
                    slot_id: None,
                    status: ClapPluginStatusVm::Quarantined {
                        reason: "Probe timed out after 3000 ms".to_owned(),
                    },
                },
            ],
            ..SettingsDialogVm::default()
        }
    }

    #[test]
    fn n3v_custom_folders_and_plugin_pages_are_independent_in_the_narrow_window() {
        use crate::shell::V2Workbench;
        use crate::snapshot::{test_fixture_vm, V2Action};
        use purloom_ui_core::{InputEvent, PointerButton};

        let mut wb = V2Workbench::bundled_for_tests(test_fixture_vm());
        let mut vm = sample_vm();
        vm.selected_insert = Some(conflicting_insert());
        vm.clap_search_paths.clear();
        vm.clap_plugins.resize(6, vm.clap_plugins[0].clone());
        wb.vm.settings = vm;
        wb.open_preferences_tab(SettingsTab::Extensions);
        let draw = |wb: &mut V2Workbench| {
            let _ = wb.frame(760, 480, 2., 0.016, &[]);
            layout_settings_modal(
                Rect::new(0., 0., 760., 480.),
                &wb.settings_state,
                &wb.vm.settings,
            )
        };
        let click = |pos, button, t| {
            [
                InputEvent::PointerDown {
                    pos,
                    button,
                    mods: Modifiers::default(),
                    time: t,
                },
                InputEvent::PointerUp {
                    pos,
                    button,
                    time: t + 0.01,
                },
            ]
        };
        let tap = |wb: &mut V2Workbench, id: WidgetId, t| {
            let pos = wb.hit_stack().get(id).unwrap().rect.center();
            assert_eq!(wb.hit_stack().hit(pos, Sense::CLICK).unwrap().id, id);
            wb.frame(760, 480, 2., 0.016, &click(pos, PointerButton::Primary, t))
                .actions
        };
        let empty = draw(&mut wb);
        assert!(empty.folder.is_none());
        let add = empty.add_plugin_folder.unwrap();
        assert!(add.right() < empty.clap_rescan_btn.unwrap().x);
        assert!(add
            .intersect(empty.clap_default_paths_toggle.unwrap())
            .is_empty());
        let primary = PointerButton::Primary;
        let pair = [
            click(add.center(), primary, 0.1),
            click(add.center(), primary, 0.17),
        ]
        .concat();
        assert_eq!(
            wb.frame(760, 480, 2., 0.016, &pair).actions,
            [V2Action::AddPluginSearchPath]
        );

        wb.vm.settings.clap_search_paths = (0..9)
            .map(|i| format!("/测试/{}/选区 {i}", "素材目录".repeat(30)))
            .collect();
        for index in 0..9 {
            let layout = draw(&mut wb);
            let folder = layout.folder.as_ref().unwrap();
            assert_eq!(folder.index, index);
            assert_eq!(layout.clap_rows.len(), 1);
            let card = layout.clap_rows[0].row_rect;
            assert!(folder.rect.bottom() < card.y && card.bottom() <= layout.body.bottom());
            assert!(folder.rect.y >= layout.selected_insert.unwrap().rect.bottom());
            assert_eq!(
                wb.hit_stack().get(ID_SETTINGS_PREV_FOLDER).is_some(),
                index > 0
            );
            assert_eq!(
                wb.hit_stack().get(ID_SETTINGS_NEXT_FOLDER).is_some(),
                index < 8
            );
            if index < 8 {
                assert!(tap(&mut wb, ID_SETTINGS_NEXT_FOLDER, 1. + index as f64).is_empty());
            }
        }
        for page in 0..5 {
            assert_eq!(draw(&mut wb).clap_rows[0].index, page);
            assert!(tap(&mut wb, ID_SETTINGS_PLUGIN_NEXT, 10. + page as f64).is_empty());
        }
        let end = draw(&mut wb);
        assert_eq!(end.clap_rows[0].index, 5);
        let last = end.folder.unwrap();
        assert_eq!(last.index, 8);
        assert_eq!(
            tap(&mut wb, last.remove_id, 16.),
            [V2Action::RemovePluginSearchPath {
                index: 8,
                path: wb.vm.settings.clap_search_paths[8].clone()
            }]
        );
        wb.vm.settings.clap_search_paths.pop();
        assert_eq!(draw(&mut wb).folder.unwrap().index, 7);
        assert!(tap(&mut wb, ID_SETTINGS_PREV_FOLDER, 17.).is_empty());
        let previous = draw(&mut wb);
        assert_eq!(previous.folder.unwrap().index, 6);
        assert_eq!(previous.clap_rows[0].index, 5);
        wb.settings_state.select_plugin_folder(3);
        let folder = draw(&mut wb).folder.unwrap();
        assert_eq!(folder.index, 3);
        assert!(wb
            .frame(
                760,
                480,
                2.,
                0.016,
                &click(folder.remove().center(), PointerButton::Secondary, 18.)
            )
            .actions
            .is_empty());
        assert!(wb
            .frame(
                760,
                480,
                2.,
                0.016,
                &click(
                    empty.clap_rescan_btn.unwrap().center(),
                    PointerButton::Secondary,
                    18.2
                )
            )
            .actions
            .is_empty());
        wb.vm.settings.plugin_job_pending = true;
        let _ = draw(&mut wb);
        for id in [
            ID_SETTINGS_ADD_FOLDER,
            ID_SETTINGS_CLAP_DEFAULT_PATHS,
            ID_SETTINGS_CLAP_RESCAN,
            folder.remove_id,
        ] {
            assert!(wb.hit_stack().get(id).is_none());
        }
        wb.vm.settings.plugin_job_pending = false;
        wb.vm.settings.scan_pending = true;
        let _ = draw(&mut wb);
        for id in [
            ID_SETTINGS_ADD_FOLDER,
            ID_SETTINGS_CLAP_DEFAULT_PATHS,
            folder.remove_id,
        ] {
            assert!(wb.hit_stack().get(id).is_none());
        }
        for (n, rect) in [
            add,
            empty.clap_default_paths_toggle.unwrap(),
            folder.remove(),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(wb
                .frame(
                    760,
                    480,
                    2.,
                    0.016,
                    &click(rect.center(), primary, 19. + n as f64)
                )
                .actions
                .is_empty());
            assert!(wb.settings_state.open);
        }
    }

    #[test]
    fn n3v_picker_lifetime_and_remove_targets_reject_stale_controls() {
        let mut vm = sample_vm();
        vm.clap_search_paths.push("其他目录".into());
        let mut state = SettingsModalState {
            plugin_picker_epoch: u64::MAX,
            ..Default::default()
        };
        state.open_tab(SettingsTab::Extensions);
        assert_eq!(state.plugin_picker_epoch, 0);
        let win = Rect::new(0., 0., 760., 480.);
        let old = layout_settings_modal(win, &state, &vm);
        let remove = old.folder.as_ref().unwrap().remove_id;
        vm.clap_search_paths.swap(0, 1);
        let fresh = layout_settings_modal(win, &state, &vm);
        for layout in [&old, &fresh] {
            assert_eq!(
                handle_settings_modal_click(remove, &mut state, layout, &vm),
                None
            );
        }
        let current = fresh.folder.as_ref().unwrap().remove_id;
        vm.scan_pending = true;
        for id in [
            ID_SETTINGS_ADD_FOLDER,
            ID_SETTINGS_CLAP_DEFAULT_PATHS,
            current,
        ] {
            assert_eq!(
                handle_settings_modal_click(id, &mut state, &fresh, &vm),
                None
            );
        }
        vm.scan_pending = false;
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_TAB_BASE.child(1), &mut state, &fresh, &vm),
            Some(SettingsUiAction::SelectTab(SettingsTab::Audio))
        );
        assert_eq!(state.plugin_picker_epoch, 1);
        let audio = layout_settings_modal(win, &state, &vm);
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_TAB_BASE.child(4), &mut state, &audio, &vm),
            Some(SettingsUiAction::SelectTab(SettingsTab::Extensions))
        );
        assert_eq!(state.plugin_picker_epoch, 2);
        state.close();
        assert_eq!(state.plugin_picker_epoch, 3);
    }

    fn scanned_row(is_vst3: bool) -> ClapPluginEntryVm {
        let mut row = sample_vm().clap_plugins.remove(0);
        row.status = ClapPluginStatusVm::Verified;
        row.slot_id = None;
        row.is_vst3 = is_vst3;
        row.insert = Some(ScannedInsertVm {
            track: 5,
            revision: 8,
            epoch: 13,
            fingerprint: [31; 32],
        });
        row
    }

    #[test]
    fn n3t_last_scanned_instrument_click_is_unique_and_scoped_to_its_track() {
        use crate::shell::V2Workbench;
        use crate::snapshot::{test_fixture_vm, V2Action};
        use purloom_ui_core::{InputEvent, PointerButton};

        let mut wb = V2Workbench::bundled_for_tests(test_fixture_vm());
        let mut vm = sample_vm();
        vm.selected_insert = None;
        vm.insert_target_name = Some("副歌 · 合成器".into());
        vm.clap_plugins = (0..9)
            .map(|i| {
                let mut row = scanned_row(i % 2 == 0);
                row.insert.as_mut().unwrap().fingerprint[31] = i;
                row
            })
            .collect();
        let ticket = vm.clap_plugins[8].insert.unwrap();
        wb.vm.settings = vm;
        wb.open_preferences_tab(SettingsTab::Extensions);
        let click = |pos, button, t| {
            [
                InputEvent::PointerDown {
                    pos,
                    button,
                    mods: Modifiers::default(),
                    time: t,
                },
                InputEvent::PointerUp {
                    pos,
                    button,
                    time: t + 0.02,
                },
            ]
        };
        let button = PointerButton::Primary;
        for page in 0..9 {
            let _ = wb.frame(760, 480, 2., 0.016, &[]);
            let Some(next) = wb.hit_stack().get(ID_SETTINGS_PLUGIN_NEXT) else {
                break;
            };
            let pos = next.rect.center();
            assert!(wb
                .frame(
                    760,
                    480,
                    2.,
                    0.016,
                    &click(pos, button, 1. + f64::from(page))
                )
                .actions
                .is_empty());
        }
        assert!(wb.hit_stack().get(ID_SETTINGS_PLUGIN_PREVIOUS).is_some());
        let id = ticket.button(8);
        let pos = wb.hit_stack().get(id).unwrap().rect.center();
        assert_eq!(wb.hit_stack().hit(pos, Sense::CLICK).unwrap().id, id);
        assert!(wb
            .frame(
                760,
                480,
                2.,
                0.016,
                &click(pos, PointerButton::Secondary, 10.)
            )
            .actions
            .is_empty());
        let presses = [click(pos, button, 11.), click(pos, button, 11.08)].concat();
        assert_eq!(
            wb.frame(760, 480, 2., 0.016, &presses).actions,
            [V2Action::InsertScannedPlugin(ticket)]
        );
        wb.vm.settings.scan_pending = true;
        let _ = wb.frame(760, 480, 2., 0.016, &[]);
        assert!(wb.hit_stack().get(id).is_none());
        assert!(wb
            .frame(760, 480, 2., 0.016, &click(pos, button, 12.))
            .actions
            .is_empty());
    }

    #[test]
    fn n3t_an_old_scan_or_reused_row_does_not_grant_insertion() {
        let mut vm = sample_vm();
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Extensions);
        let win = Rect::new(0., 0., 760., 480.);
        vm.clap_plugins = vec![scanned_row(false)];
        let ticket = vm.clap_plugins[0].insert.unwrap();
        let id = ticket.button(0);
        let original = layout_settings_modal(win, &state, &vm);
        assert_eq!(
            handle_settings_modal_click(id, &mut state, &original, &vm),
            Some(SettingsUiAction::InsertScannedPlugin(ticket))
        );
        for changed in [
            None,
            Some(ScannedInsertVm {
                track: 42,
                ..ticket
            }),
            Some(ScannedInsertVm {
                revision: 9,
                ..ticket
            }),
            Some(ScannedInsertVm {
                epoch: 14,
                ..ticket
            }),
            Some(ScannedInsertVm {
                fingerprint: [32; 32],
                ..ticket
            }),
        ] {
            vm.clap_plugins[0].insert = changed;
            assert_eq!(
                handle_settings_modal_click(id, &mut state, &original, &vm),
                None
            );
            let current = layout_settings_modal(win, &state, &vm);
            assert_eq!(
                current.clap_rows[0].action_rect.is_some(),
                changed.is_some()
            );
            assert_eq!(
                handle_settings_modal_click(id, &mut state, &current, &vm),
                None
            );
        }
        vm.clap_plugins[0].insert = Some(ticket);
        vm.scan_pending = true;
        assert!(layout_settings_modal(win, &state, &vm).clap_rows[0]
            .action_rect
            .is_none());
        assert_eq!(
            handle_settings_modal_click(id, &mut state, &original, &vm),
            None
        );
        for mut row in sample_vm().clap_plugins {
            let expected = row.action();
            row.insert = Some(ticket);
            assert_ne!(expected, ClapRowAction::None);
            assert_eq!(row.action(), expected);
        }
    }

    #[test]
    fn n3s_high_dpi_plugin_pages_reach_the_last_quarantine_without_reindexing() {
        use crate::shell::V2Workbench;
        use crate::snapshot::{test_fixture_vm, V2Action};
        use purloom_ui_core::{InputEvent, PointerButton};

        let mut wb = V2Workbench::bundled_for_tests(test_fixture_vm());
        let mut vm = sample_vm();
        vm.selected_insert = Some(conflicting_insert());
        vm.clap_search_paths.push("VST3".into());
        let quarantined = vm.clap_plugins[1].clone();
        vm.clap_plugins = (0..7)
            .map(|i| ClapPluginEntryVm {
                path: format!("fixture/plugin-{i}.vst3"),
                is_vst3: true,
                ..quarantined.clone()
            })
            .collect();
        wb.vm.settings = vm;
        wb.open_preferences_tab(SettingsTab::Extensions);
        let click = |wb: &mut V2Workbench, id: WidgetId, t: f64| {
            let pos = wb.hit_stack().get(id).unwrap().rect.center();
            assert_eq!(wb.hit_stack().hit(pos, Sense::CLICK).unwrap().id, id);
            let button = PointerButton::Primary;
            wb.frame(
                760,
                480,
                2.0,
                0.016,
                &[
                    InputEvent::PointerDown {
                        pos,
                        button,
                        mods: Modifiers::default(),
                        time: t,
                    },
                    InputEvent::PointerUp {
                        pos,
                        button,
                        time: t + 0.02,
                    },
                ],
            )
            .actions
        };
        for page in 0..7 {
            let _ = wb.frame(760, 480, 2.0, 0.016, &[]);
            let layout = layout_settings_modal(
                Rect::new(0., 0., 760., 480.),
                &wb.settings_state,
                &wb.vm.settings,
            );
            let pages = layout.plugin_pages.as_ref().unwrap();
            assert_eq!((pages.page, pages.total), (page, 7));
            assert!(
                pages.previous.right() < pages.next.x && pages.next.right() < layout.done_btn.x
            );
            assert_eq!(layout.clap_rows.len(), 1);
            assert_eq!(layout.clap_rows[0].index, page);
            assert!(layout.clap_rows[0].row_rect.bottom() <= layout.body.bottom());
            assert_eq!(
                wb.hit_stack().get(ID_SETTINGS_PLUGIN_PREVIOUS).is_some(),
                page > 0
            );
            assert_eq!(
                wb.hit_stack().get(ID_SETTINGS_PLUGIN_NEXT).is_some(),
                page < 6
            );
            if page < 6 {
                assert!(click(&mut wb, ID_SETTINGS_PLUGIN_NEXT, 1.0 + page as f64).is_empty());
            }
        }
        assert_eq!(
            click(&mut wb, ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(6), 8.0),
            [V2Action::UnquarantineClapPlugin(
                "fixture/plugin-6.vst3".into()
            )]
        );
        assert!(click(&mut wb, ID_SETTINGS_PLUGIN_PREVIOUS, 9.0).is_empty());
        assert_eq!(wb.settings_state.plugin_page, 5);
        wb.vm.settings.clap_plugins.truncate(1);
        let _ = wb.frame(760, 480, 2.0, 0.016, &[]);
        assert!(wb.hit_stack().get(ID_SETTINGS_PLUGIN_PREVIOUS).is_none());
        assert!(wb
            .hit_stack()
            .get(ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(0))
            .is_some());
    }

    #[test]
    fn n3r_extensions_scan_is_single_flight_in_the_narrow_window() {
        use crate::shell::V2Workbench;
        use crate::snapshot::{test_fixture_vm, V2Action};
        use purloom_ui_core::{InputEvent, PointerButton};

        let mut wb = V2Workbench::bundled_for_tests(test_fixture_vm());
        wb.vm.settings = sample_vm();
        wb.open_preferences_tab(SettingsTab::Extensions);
        let _ = wb.frame(760, 480, 1., 0.016, &[]);
        let layout = layout_settings_modal(
            Rect::new(0., 0., 760., 480.),
            &wb.settings_state,
            &wb.vm.settings,
        );
        let paths = layout.clap_default_paths_toggle.unwrap();
        let scan = layout.clap_rescan_btn.unwrap();
        assert!(scan.intersect(paths).is_empty());
        assert!(layout.body.right() - paths.right() > 260.0);
        let pos = scan.center();
        let button = PointerButton::Primary;
        let click = |t| {
            [
                InputEvent::PointerDown {
                    pos,
                    button,
                    mods: Modifiers::default(),
                    time: t,
                },
                InputEvent::PointerUp {
                    pos,
                    button,
                    time: t + 0.01,
                },
            ]
        };
        let clicks = [click(0.1), click(0.17)].concat();
        assert_eq!(
            wb.frame(760, 480, 1., 0.016, &clicks).actions,
            [V2Action::RescanClapPlugins]
        );
        wb.vm.settings.scan_pending = true;
        let out = wb.frame(760, 480, 1., 0.016, &click(0.7));
        assert!(out.actions.is_empty());
        assert!(wb.settings_state.open);
        assert!(wb.hit_stack().get(ID_SETTINGS_PANEL).is_some());
        for id in [
            ID_SETTINGS_CLAP_RESCAN,
            ID_SETTINGS_CLAP_RELOAD_BASE.child(0),
            ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(1),
        ] {
            assert!(wb.hit_stack().get(id).is_none());
            assert!(handle_settings_modal_click(
                id,
                &mut wb.settings_state,
                &layout,
                &wb.vm.settings
            )
            .is_none());
        }
        assert!(wb.hit_stack().get(ID_SETTINGS_DONE).is_some());
        wb.vm.settings.scan_pending = false;
        let _ = wb.frame(760, 480, 1., 0.016, &[]);
        assert!(wb.hit_stack().get(ID_SETTINGS_CLAP_RESCAN).is_some());
        assert!(wb
            .hit_stack()
            .get(ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(1))
            .is_some());
    }

    #[test]
    fn n3r_vst3_faults_have_guidance_not_a_clap_reload_button() {
        let mut vm = sample_vm();
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Extensions);
        let win = Rect::new(0., 0., 760., 480.);
        let clap = layout_settings_modal(win, &state, &vm);
        let id = ID_SETTINGS_CLAP_RELOAD_BASE.child(0);
        vm.clap_plugins[0].is_vst3 = true;
        vm.clap_plugins[1].is_vst3 = true;
        assert!(handle_settings_modal_click(id, &mut state, &clap, &vm).is_none());
        let layout = layout_settings_modal(win, &state, &vm);
        assert!(layout.clap_rows[0].action_rect.is_none());
        assert_eq!(
            layout.clap_rows[1].action_kind,
            ClapRowAction::Unquarantine(vm.clap_plugins[1].path.clone())
        );
        let row = &mut vm.clap_plugins[0];
        assert!(row
            .status_label(ThemeId::Day.palette())
            .1
            .contains("无法直接重载"));
        row.reconnect_from_saved = true;
        for status in [
            row.status.clone(),
            ClapPluginStatusVm::Bypassed {
                slot_id: 7,
                generation: 2,
            },
        ] {
            row.status = status;
            assert_eq!(row.action(), ClapRowAction::None);
            assert!(row
                .status_label(ThemeId::Day.palette())
                .1
                .contains("重新连接"));
        }
    }

    fn selected_insert(connected: bool) -> SelectedInsertVm {
        SelectedInsertVm {
            track: 17,
            slot_id: 901,
            track_name: "主唱".repeat(40),
            plugin_name: "Chorus".repeat(32),
            saved: true,
            connected,
            can_snapshot: connected,
            busy: false,
            conflict: None,
        }
    }

    #[test]
    fn selected_insert_buttons_send_the_exact_track_and_slot_from_the_plugin_page() {
        use crate::shell::V2Workbench;
        use crate::snapshot::{test_fixture_vm, V2Action};
        use purloom_ui_core::{InputEvent, Modifiers, PointerButton};

        for (width, height, connected, control, expected) in [
            (
                760,
                480,
                true,
                ID_SETTINGS_INSERT_SNAPSHOT,
                V2Action::SnapshotExternalInsert {
                    track: 17,
                    slot_id: 901,
                },
            ),
            (
                960,
                600,
                false,
                ID_SETTINGS_INSERT_RESTORE,
                V2Action::RestoreSavedInsert {
                    track: 17,
                    slot_id: 901,
                },
            ),
            (
                1440,
                900,
                true,
                ID_SETTINGS_INSERT_FORGET,
                V2Action::ForgetSavedInsert {
                    track: 17,
                    slot_id: 901,
                },
            ),
        ] {
            let mut wb = V2Workbench::bundled_for_tests(test_fixture_vm());
            let mut settings = sample_vm();
            settings.selected_insert = Some(selected_insert(connected));
            settings
                .clap_plugins
                .resize(100, settings.clap_plugins[0].clone());
            wb.vm.settings = settings;
            wb.open_preferences_tab(SettingsTab::Extensions);
            let _ = wb.frame(width, height, 1., 1. / 60., &[]);
            let hits = wb.hit_stack();
            let id = control.child(17).child(901);
            let button = hits.get(id).unwrap().rect;
            let primary = if connected {
                ID_SETTINGS_INSERT_SNAPSHOT
            } else {
                ID_SETTINGS_INSERT_RESTORE
            };
            let primary = hits.get(primary.child(17).child(901)).unwrap().rect;
            let forget = hits
                .get(ID_SETTINGS_INSERT_FORGET.child(17).child(901))
                .unwrap()
                .rect;
            assert!(primary.intersect(forget).is_empty());
            let scan = hits.get(ID_SETTINGS_CLAP_RESCAN).unwrap().rect;
            for rect in [primary, forget] {
                assert!(rect.x >= 0. && rect.right() <= width as f32 && rect.bottom() < scan.y);
            }
            let pos = button.center();
            assert_eq!(hits.hit(pos, Sense::CLICK).unwrap().id, id);
            let out = wb.frame(
                width,
                height,
                1.,
                1. / 60.,
                &[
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
                ],
            );
            assert_eq!(out.actions, [expected]);
        }
    }

    fn conflicting_insert() -> SelectedInsertVm {
        SelectedInsertVm {
            conflict: Some(InsertConflictVm {
                live_track: 23,
                live_slot: 901,
                epoch: 4,
                revision: 55,
                live_name: "鼓组 · 临时合成器".to_owned(),
            }),
            ..selected_insert(false)
        }
    }

    #[test]
    fn selected_insert_conflict_requires_two_distinct_primary_clicks_on_the_same_target() {
        use crate::shell::V2Workbench;
        use crate::snapshot::{test_fixture_vm, V2Action};
        use purloom_ui_core::{InputEvent, PointerButton};

        for (width, height) in [(760, 480), (1440, 900)] {
            let mut wb = V2Workbench::bundled_for_tests(test_fixture_vm());
            wb.vm.settings.selected_insert = Some(conflicting_insert());
            wb.open_preferences_tab(SettingsTab::Extensions);
            let draw = |wb: &mut V2Workbench| {
                let _ = wb.frame(width, height, 1., 1. / 60., &[]);
            };
            let click = |wb: &mut V2Workbench, pos, button, time: f64| {
                wb.frame(
                    width,
                    height,
                    1.,
                    1. / 60.,
                    &[
                        InputEvent::PointerDown {
                            pos,
                            button,
                            mods: Modifiers::default(),
                            time,
                        },
                        InputEvent::PointerUp {
                            pos,
                            button,
                            time: time + 0.01,
                        },
                    ],
                )
                .actions
            };
            let key = |id: WidgetId| {
                id.child(17)
                    .child(901)
                    .child(23)
                    .child(901)
                    .child(4)
                    .child(55)
            };
            draw(&mut wb);
            let start = wb
                .hit_stack()
                .get(key(ID_SETTINGS_INSERT_RELEASE))
                .unwrap()
                .rect;
            for id in [
                ID_SETTINGS_INSERT_SNAPSHOT,
                ID_SETTINGS_INSERT_RESTORE,
                ID_SETTINGS_INSERT_FORGET,
            ] {
                assert!(wb.hit_stack().get(id.child(17).child(901)).is_none());
            }
            let primary = PointerButton::Primary;
            assert!(click(&mut wb, start.center(), primary, 0.10).is_empty());
            draw(&mut wb);
            let confirm = wb
                .hit_stack()
                .get(key(ID_SETTINGS_INSERT_CONFIRM))
                .unwrap()
                .rect;
            assert!(start.intersect(confirm).is_empty());
            assert_eq!(
                wb.hit_stack()
                    .get(key(ID_SETTINGS_INSERT_CANCEL))
                    .unwrap()
                    .rect,
                start
            );
            assert!(click(&mut wb, start.center(), primary, 0.17).is_empty());
            draw(&mut wb);
            assert!(wb
                .hit_stack()
                .get(key(ID_SETTINGS_INSERT_CONFIRM))
                .is_none());
            assert!(click(&mut wb, start.center(), primary, 0.60).is_empty());
            wb.vm.settings.selected_insert = None;
            draw(&mut wb);
            wb.vm.settings.selected_insert = Some(conflicting_insert());
            draw(&mut wb);
            assert!(wb
                .hit_stack()
                .get(key(ID_SETTINGS_INSERT_CONFIRM))
                .is_none());
            assert!(click(&mut wb, start.center(), primary, 1.0).is_empty());
            assert!(click(&mut wb, confirm.center(), PointerButton::Secondary, 1.3).is_empty());
            assert_eq!(
                click(&mut wb, confirm.center(), primary, 1.6),
                [V2Action::ReleaseInsertConflict {
                    track: 17,
                    slot_id: 901,
                    live_track: 23,
                    live_slot: 901,
                    epoch: 4,
                    revision: 55,
                }]
            );
            draw(&mut wb);
            assert!(wb
                .hit_stack()
                .get(key(ID_SETTINGS_INSERT_CONFIRM))
                .is_none());
        }
    }

    #[test]
    fn selected_insert_conflict_never_uses_an_old_confirmation() {
        let mut state = SettingsModalState::default();
        let mut vm = sample_vm();
        let win = Rect::new(0., 0., 960., 600.);
        for case in [
            "track",
            "slot",
            "live_track",
            "live_slot",
            "epoch",
            "revision",
            "name",
            "busy",
            "close",
            "tab",
        ] {
            state.open_tab(SettingsTab::Extensions);
            vm.selected_insert = Some(conflicting_insert());
            let row = layout_settings_modal(win, &state, &vm);
            let start = row.selected_insert.as_ref().unwrap().buttons[0].unwrap().0;
            assert_eq!(
                handle_settings_modal_click(start, &mut state, &row, &vm),
                None
            );
            let armed = layout_settings_modal(win, &state, &vm);
            let confirm = armed.selected_insert.as_ref().unwrap().buttons[1]
                .unwrap()
                .0;
            let current = vm.selected_insert.as_mut().unwrap();
            let conflict = current.conflict.as_mut().unwrap();
            match case {
                "track" => current.track += 1,
                "slot" => current.slot_id += 1,
                "live_track" => conflict.live_track += 1,
                "live_slot" => conflict.live_slot += 1,
                "epoch" => conflict.epoch += 1,
                "revision" => conflict.revision += 1,
                "name" => conflict.live_name.push('X'),
                "busy" => current.busy = true,
                "close" => {
                    state.close();
                    state.open_tab(SettingsTab::Extensions);
                }
                "tab" => {
                    state.open_tab(SettingsTab::Audio);
                    state.open_tab(SettingsTab::Extensions);
                }
                _ => unreachable!(),
            }
            assert_eq!(
                handle_settings_modal_click(confirm, &mut state, &armed, &vm),
                None,
                "{case}"
            );
            vm.selected_insert = Some(conflicting_insert());
            assert_eq!(
                handle_settings_modal_click(confirm, &mut state, &armed, &vm),
                None,
                "{case}"
            );
        }
    }

    #[test]
    fn selected_insert_rejects_stale_busy_or_unavailable_controls() {
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Extensions);
        let mut vm = sample_vm();
        let win = Rect::new(0., 0., 960., 600.);
        let snapshot = ID_SETTINGS_INSERT_SNAPSHOT.child(17).child(901);
        let forget = ID_SETTINGS_INSERT_FORGET.child(17).child(901);
        let restore = ID_SETTINGS_INSERT_RESTORE.child(17).child(901);
        vm.selected_insert = Some(selected_insert(true));
        let layout = layout_settings_modal(win, &state, &vm);
        for target in [
            SelectedInsertVm {
                track: 18,
                ..selected_insert(true)
            },
            SelectedInsertVm {
                slot_id: 902,
                ..selected_insert(true)
            },
            SelectedInsertVm {
                busy: true,
                ..selected_insert(true)
            },
        ] {
            vm.selected_insert = Some(target);
            for id in [snapshot, forget, restore] {
                assert_eq!(
                    handle_settings_modal_click(id, &mut state, &layout, &vm),
                    None
                );
            }
        }
        let mut hits = HitStack::new();
        register_settings_modal_hits(&layout_settings_modal(win, &state, &vm), &mut hits);
        assert!(hits.get(snapshot).is_none() && hits.get(forget).is_none());
        vm.selected_insert = Some(SelectedInsertVm {
            saved: false,
            ..selected_insert(true)
        });
        let mut hits = HitStack::new();
        register_settings_modal_hits(&layout_settings_modal(win, &state, &vm), &mut hits);
        assert!(
            hits.get(snapshot).is_some()
                && hits.get(forget).is_none()
                && hits.get(restore).is_none()
        );
        vm.selected_insert.as_mut().unwrap().can_snapshot = false;
        assert_eq!(
            handle_settings_modal_click(snapshot, &mut state, &layout, &vm),
            None
        );
        vm.selected_insert = None;
        assert_eq!(
            handle_settings_modal_click(forget, &mut state, &layout, &vm),
            None
        );
    }

    #[test]
    fn settings_modal_emits_zero_blur_across_all_five_themes_and_all_tabs() {
        let vm = sample_vm();
        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let ws = Workspace::default();
        let input = InputState::new();
        let mut text = TextEngine::bundled_only();

        for theme in ThemeId::ALL {
            let pal = theme.palette();
            let craft = ThemeCraft::for_theme(theme);
            for tab in SettingsTab::ALL {
                let mut state = SettingsModalState::default();
                state.open_tab(tab);
                let layout = layout_settings_modal(win, &state, &vm);
                assert!(layout.rect.x >= win.x && layout.rect.right() <= win.right());
                assert!(layout.rect.y >= win.y && layout.rect.bottom() <= win.bottom());

                let mut cmds = Vec::new();
                let mut ctx = PaintCtx::with_palette(theme, pal, &craft, &mut text, &mut cmds);
                paint_settings_modal(&mut ctx, &layout, &state, &vm, &ws, &input);
                assert!(
                    !cmds.iter().any(|c| matches!(
                        c,
                        Command::PushLayer {
                            backdrop: Some(Backdrop::Blur { .. }),
                            ..
                        }
                    )),
                    "Settings modal on {theme:?} / {tab:?} must never blur over text"
                );
            }
        }
    }

    #[test]
    fn settings_count_in_and_routing_are_distinct_interactive_controls_in_both_layouts() {
        let vm = sample_vm();
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Audio);
        for width in [860.0, 1440.0] {
            let layout = layout_settings_modal(Rect::new(0.0, 0.0, width, 900.0), &state, &vm);
            assert!(layout.count_in.is_some());
            let mut hits = HitStack::new();
            register_settings_modal_hits(&layout, &mut hits);
            let count = hits.get(ID_SETTINGS_COUNT_IN).expect("count-in control");
            let route = hits
                .get(ID_SETTINGS_METRONOME_ROUTING)
                .expect("routing control");
            assert_eq!(Some(count.rect), layout.count_in);
            assert_eq!(Some(route.rect), layout.met_routing);
            assert!(route.rect.right() <= count.rect.x || count.rect.right() <= route.rect.x);
        }
    }

    #[test]
    fn settings_modal_clicks_and_shortcut_capture_behave_accurately() {
        let vm = sample_vm();
        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Audio);
        let layout = layout_settings_modal(win, &state, &vm);

        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_AUDIO_SR_BASE.child(2),
                &mut state,
                &layout,
                &vm
            ),
            Some(SettingsUiAction::SetSampleRate(96_000))
        );
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_AUDIO_BUF_BASE.child(0),
                &mut state,
                &layout,
                &vm
            ),
            Some(SettingsUiAction::SetBufferSize(64))
        );
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_COUNT_IN, &mut state, &layout, &vm),
            Some(SettingsUiAction::CycleCountInBars)
        );

        state.open_tab(SettingsTab::Shortcuts);
        state.shortcut_query = "quant".to_owned();
        let sc_layout = layout_settings_modal(win, &state, &vm);
        assert_eq!(sc_layout.shortcut_rows.len(), 1);
        assert_eq!(sc_layout.shortcut_rows[0].action_id, "quantize");

        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_SHORTCUT_REBIND_BASE.child(0),
                &mut state,
                &sc_layout,
                &vm
            ),
            Some(SettingsUiAction::BeginShortcutCapture(
                "quantize".to_owned()
            ))
        );
        assert_eq!(state.capturing_action_id.as_deref(), Some("quantize"));

        // Pressing Esc cancels capture without closing modal
        let (handled, captured) =
            handle_settings_key(&mut state, None, Key::Escape, Modifiers::default());
        assert!(handled);
        assert!(captured.is_none());
        assert!(state.open);
        assert!(state.capturing_action_id.is_none());

        state.open_tab(SettingsTab::Extensions);
        let ext_layout = layout_settings_modal(win, &state, &vm);
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_CLAP_RESCAN, &mut state, &ext_layout, &vm),
            Some(SettingsUiAction::RescanClapPlugins)
        );
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_CLAP_RELOAD_BASE.child(0),
                &mut state,
                &ext_layout,
                &vm
            ),
            Some(SettingsUiAction::ReloadClapWorker(7))
        );
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(1),
                &mut state,
                &ext_layout,
                &vm
            ),
            Some(SettingsUiAction::UnquarantineClapPlugin(
                r"C:\CLAP\FaultyVerb.clap".to_owned()
            ))
        );
    }

    #[test]
    fn output_requires_a_running_device_and_measurements_before_showing_connected() {
        let mut idle = CurrentOutputVm::default();
        assert!(!idle.has_device());
        assert_eq!(idle.rate_label(), "—");
        assert_eq!(idle.buffer_label(12.), "—");
        idle.state = OutputStateVm::Running;
        assert!(!idle.has_device());
        idle.sample_rate = Some(44_100);
        idle.buffer_frames = Some(128);
        assert!(idle.has_device());
        assert_eq!(idle.rate_label(), "44.1 kHz");
        assert_eq!(idle.buffer_label(11.25), "128 · 11.25 ms");
        for state in [
            OutputStateVm::Muted,
            OutputStateVm::Starting,
            OutputStateVm::Rebuilding,
            OutputStateVm::Failed,
            OutputStateVm::Offline,
        ] {
            idle.state = state;
            assert!(!idle.has_device());
            assert_ne!(idle.label(), "已连接");
        }
    }

    #[test]
    fn settings_navigation_and_shortcut_search_share_chinese_names_without_losing_ids() {
        assert_eq!(
            SettingsTab::ALL.map(SettingsTab::label),
            ["常规", "音频", "快捷键", "主题与外观", "扩展与插件"]
        );
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Shortcuts);
        let vm = SettingsDialogVm {
            shortcuts: vec![
                ShortcutEntryVm {
                    action_id: "open_plugin_preferences".into(),
                    label: "Plugin Preferences…".into(),
                    scope: "Global".into(),
                    binding: "Ctrl+,".into(),
                    ..Default::default()
                },
                ShortcutEntryVm {
                    action_id: "extension.custom".into(),
                    label: "花间".into(),
                    scope: "Piano Roll".into(),
                    ..Default::default()
                },
            ]
            .into(),
            ..Default::default()
        };
        let layout = layout_settings_modal(Rect::new(0.0, 0.0, 960.0, 600.0), &state, &vm);
        assert_eq!(
            layout
                .nav_groups
                .iter()
                .map(|group| group.heading)
                .collect::<Vec<_>>(),
            ["工作区", "外观", "插件"]
        );
        for query in [
            "插件设置",
            "全局",
            "Plugin Preferences",
            "open_plugin_preferences",
            "ctrl+,",
        ] {
            state.shortcut_query = query.into();
            let matches = filtered_shortcuts(&vm, &state);
            assert_eq!(matches.len(), 1, "{query}");
            assert_eq!(matches[0].action_id, "open_plugin_preferences");
        }
        state.shortcut_scope = SHORTCUT_SCOPES
            .iter()
            .position(|key| *key == "Piano Roll")
            .unwrap();
        state.shortcut_query = "花间".into();
        assert_eq!(
            filtered_shortcuts(&vm, &state)[0].action_id,
            "extension.custom"
        );
        state.shortcut_query = "钢琴卷帘".into();
        assert_eq!(filtered_shortcuts(&vm, &state)[0].label, "花间");
    }

    #[test]
    fn the_recovery_prompt_speaks_chinese() {
        let prompt = CrashRecoveryPromptVm {
            open: true,
            project_title: "Midnight".to_owned(),
            project_path: "/music/Midnight".to_owned(),
            revision: 42,
            timestamp_label: "3 分钟前".to_owned(),
            checkpoint_file: "checkpoint-rev-42.purloom".to_owned(),
            corrupted_reason: None,
        };
        let texts = crash_recovery_texts(&prompt);
        assert_eq!(texts.title, "要恢复未保存的更改吗？");
        assert_eq!(texts.project_label, "工程：");
        assert_eq!(texts.project_name, "Midnight");
        assert_eq!(texts.project_revision, "  ·  修订 42");
        assert_eq!(
            texts.detail,
            "检查点：checkpoint-rev-42.purloom（3 分钟前），已通过 BLAKE3 校验"
        );
        assert_eq!(texts.discard, "丢弃更改");
        assert_eq!(texts.recover, "恢复更改");

        let damaged = CrashRecoveryPromptVm {
            corrupted_reason: Some("BLAKE3 mismatch".to_owned()),
            ..prompt
        };
        let texts = crash_recovery_texts(&damaged);
        assert_eq!(texts.title, "崩溃恢复检查点已损坏");
        assert_eq!(texts.detail, "完整性校验失败：BLAKE3 mismatch");
    }

    fn ten_per_char(text: &str) -> f32 {
        text.chars().count() as f32 * 10.0
    }

    #[test]
    fn a_long_name_gives_way_to_what_follows_it() {
        let fit = |name: &str, width: f32| {
            fit_keeping_suffix("工程：", name, "  ·  修订 42", width, &mut ten_per_char)
        };
        assert_eq!(fit("Mid", 200.0), "工程：Mid  ·  修订 42");
        assert_eq!(fit("Midnight Sessions", 200.0), "工程：Midnig…  ·  修订 42");
        assert_eq!(
            fit("Midnight Sessions", 100.0),
            "工程：Midnight Sessions  ·  修订 42"
        );
        assert_eq!(fit("", 100.0), "工程：  ·  修订 42");
    }

    #[test]
    fn a_long_path_keeps_its_start_and_its_end() {
        let path = "/studio/clients/northern-lights/Midnight";
        assert_eq!(fit_middle(path, 400.0, &mut ten_per_char), path);
        assert_eq!(
            fit_middle(path, 150.0, &mut ten_per_char),
            "/stu…s/Midnight"
        );
        assert_eq!(fit_middle(path, 5.0, &mut ten_per_char), "…");
    }

    #[test]
    fn crash_recovery_and_clap_banner_clicks_and_hits_work() {
        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let rec_vm = CrashRecoveryPromptVm {
            open: true,
            project_title: "Midnight".to_owned(),
            project_path: r"D:\Projects\Midnight".to_owned(),
            revision: 42,
            timestamp_label: "刚刚".to_owned(),
            checkpoint_file: "checkpoint-rev-42.purloom".to_owned(),
            corrupted_reason: None,
        };
        let rec_lay = layout_crash_recovery_modal(win, &rec_vm);
        let mut hits = HitStack::new();
        register_crash_recovery_hits(&rec_lay, &mut hits);
        assert_eq!(
            handle_crash_recovery_click(ID_RECOVERY_RECOVER),
            Some(SettingsUiAction::RecoverLastSession)
        );
        assert_eq!(
            handle_crash_recovery_click(ID_RECOVERY_DISCARD),
            Some(SettingsUiAction::DiscardRecovery)
        );

        let banner_vm = ClapCrashBannerVm {
            visible: true,
            slot_id: 9,
            device_id: Some(15),
            plugin_name: "Surge XT".to_owned(),
            generation: 3,
            fault_summary: "Watchdog timeout (100 ms)".to_owned(),
            auto_bypassed: true,
            details_open: true,
        };
        let banner_lay = layout_clap_crash_banner(Rect::new(0.0, 48.0, 900.0, 500.0), &banner_vm);
        assert!(banner_lay.details_rect.is_some());
        assert_eq!(
            handle_clap_crash_banner_click(ID_CLAP_BANNER_RELOAD, &banner_vm),
            Some(SettingsUiAction::CrashBannerReload(9))
        );
        assert_eq!(
            handle_clap_crash_banner_click(ID_CLAP_BANNER_BYPASS, &banner_vm),
            Some(SettingsUiAction::CrashBannerBypass(9))
        );
        assert_eq!(
            handle_clap_crash_banner_click(ID_CLAP_BANNER_DETAILS, &banner_vm),
            Some(SettingsUiAction::CrashBannerToggleDetails)
        );
    }

    #[test]
    fn theme_center_left_nav_craft_backdrop_and_create_actions_stay_disjoint_and_responsive() {
        let mut vm = sample_vm();
        vm.custom_theme_name = Some("Studio Custom".to_owned());
        vm.custom_theme_id = Some("studio_custom".to_owned());
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Theme);

        for (w, h) in [(1280.0_f32, 800.0_f32), (1440.0, 900.0), (1920.0, 1080.0)] {
            let win = Rect::new(0.0, 0.0, w, h);
            for tab in SettingsTab::ALL {
                state.open_tab(tab);
                let lay = layout_settings_modal(win, &state, &vm);
                assert!(lay.rect.width <= 1320.0 && lay.rect.height <= 840.0);
                assert!(lay.nav_rail.right() < lay.body.x);

                let mut hits = HitStack::new();
                register_settings_modal_hits(&lay, &mut hits);
                let regions: Vec<&HitRegion> = hits
                    .regions()
                    .iter()
                    .filter(|r| {
                        !matches!(r.id, ID_SETTINGS_BG | ID_SETTINGS_PANEL) && !r.rect.is_empty()
                    })
                    .collect();
                for i in 0..regions.len() {
                    for b in &regions[(i + 1)..] {
                        let inter = regions[i].rect.intersect(b.rect);
                        assert!(
                            inter.is_empty() || inter.area() < 0.5,
                            "settings overlap at {w}x{h} {tab:?}: {:?} vs {:?}",
                            regions[i].id,
                            b.id
                        );
                    }
                }
            }
        }

        state.open_tab(SettingsTab::Theme);
        let lay = layout_settings_modal(Rect::new(0.0, 0.0, 1920.0, 1080.0), &state, &vm);
        // 4 built-in + 3 curated + 1 custom active = 8 cards in 3 columns
        assert_eq!(lay.theme_cards.len(), 8);
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_THEME_CARD_BASE.child(3),
                &mut state,
                &lay,
                &vm
            ),
            Some(SettingsUiAction::SetTheme(ThemeId::Tide))
        );
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_THEME_CARD_BASE.child(4),
                &mut state,
                &lay,
                &vm
            ),
            Some(SettingsUiAction::ApplyCuratedTheme(
                CuratedThemeKind::AnodizedAluminum
            ))
        );
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_CRAFT_BASE.child(2), &mut state, &lay, &vm),
            Some(SettingsUiAction::SetControlCraft(Some(
                ControlCraft::Letterpress
            )))
        );
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_BACKDROP_PRESET_BASE.child(2),
                &mut state,
                &lay,
                &vm
            ),
            Some(SettingsUiAction::SetBackdropPreset(
                BackdropPresetKind::GradientWave
            ))
        );
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_THEME_BACKDROP_IMAGE, &mut state, &lay, &vm),
            Some(SettingsUiAction::PickCustomBackdropImage)
        );
        assert_eq!(
            handle_settings_modal_click(
                ID_SETTINGS_THEME_CREATE_FROM_CURRENT,
                &mut state,
                &lay,
                &vm
            ),
            Some(SettingsUiAction::CreateThemeFromCurrent)
        );
    }

    #[test]
    fn theme_center_960x600_and_all_resolutions_keep_all_controls_visible_disjoint_and_unclipped() {
        let mut vm = sample_vm();
        vm.custom_theme_name = Some("Studio Custom".to_owned());
        vm.custom_theme_id = Some("studio_custom".to_owned());
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Theme);
        let mut text = TextEngine::bundled_only();

        for (w, h) in [
            (960.0_f32, 600.0_f32),
            (1280.0, 800.0),
            (1440.0, 900.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
        ] {
            let win = Rect::new(0.0, 0.0, w, h);
            let lay = layout_settings_modal(win, &state, &vm);

            assert_eq!(lay.theme_cards.len(), 8, "missing cards at {w}x{h}");
            assert_eq!(
                lay.craft_buttons.len(),
                5,
                "missing craft buttons at {w}x{h}"
            );
            assert_eq!(
                lay.backdrop_presets.len(),
                4,
                "missing backdrop presets at {w}x{h}"
            );
            assert!(
                lay.backdrop_image_btn.is_some(),
                "missing backdrop_image_btn at {w}x{h}"
            );
            assert!(
                lay.theme_import_btn.is_some(),
                "missing theme_import_btn at {w}x{h}"
            );
            assert!(
                lay.theme_create_btn.is_some(),
                "missing theme_create_btn at {w}x{h}"
            );
            assert!(
                lay.ambient_chip.is_some(),
                "missing ambient_chip at {w}x{h}"
            );
            assert!(
                lay.reduced_motion_toggle.is_some(),
                "missing reduced_motion_toggle at {w}x{h}"
            );
            assert!(
                lay.reduce_transparency_toggle.is_some(),
                "missing reduce_transparency_toggle at {w}x{h}"
            );

            let mut hits = HitStack::new();
            register_settings_modal_hits(&lay, &mut hits);
            let regions: Vec<&HitRegion> = hits
                .regions()
                .iter()
                .filter(|r| {
                    !matches!(r.id, ID_SETTINGS_BG | ID_SETTINGS_PANEL) && !r.rect.is_empty()
                })
                .collect();
            for region in &regions {
                assert!(
                    region.rect.y >= lay.rect.y
                        && region.rect.bottom() <= lay.rect.bottom() + 1.0
                        && region.rect.x >= lay.rect.x
                        && region.rect.right() <= lay.rect.right() + 1.0,
                    "control {:?} out of modal bounds at {w}x{h}: {:?}",
                    region.id,
                    region.rect
                );
            }
            for i in 0..regions.len() {
                for b in &regions[(i + 1)..] {
                    let inter = regions[i].rect.intersect(b.rect);
                    assert!(
                        inter.is_empty() || inter.area() < 0.5,
                        "overlap at {w}x{h}: {:?} vs {:?}",
                        regions[i].id,
                        b.id
                    );
                }
            }

            let first_bp = lay.backdrop_presets[0].1;
            let bp_avail = first_bp.x - lay.body.x - 18.0;
            let bp_title = text.shape_line("Backdrop", &type_scale::LABEL_12, None);
            let bp_sub = text.shape_line("Shader or custom image", &type_scale::SMALL_10_5, None);
            assert!(
                bp_avail >= bp_title.width && bp_avail >= bp_sub.width,
                "Backdrop labels clipped at {w}x{h}: avail={bp_avail}, title={}, sub={}",
                bp_title.width,
                bp_sub.width
            );
        }
    }
}
