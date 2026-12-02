//! Non-blurred modal dialogs & inline plugin crash banner for Purloom Studio v2:
//! - `SettingsModal`: `General`, `Audio`, `Shortcuts`, `Theme`, `Extensions / CLAP`
//! - `CrashRecoveryModal`: startup recovery journal prompt (`Recover Last Session` / `Discard Recovery`)
//! - `ClapCrashBanner`: inline worker fault banner (`Plugin X crashed — Reload | Bypass | Details`)
//!
//! All cards render opaque/crisp with subtle `E4Float` drop shadows and zero `Backdrop::Blur`
//! over readable body text.

use purloom_gfx::{Color, Command, Point, Rect};
use purloom_ui_core::{
    radius, type_scale, AmbientMode, CursorIcon, Dismiss, HitRegion, HitStack, InputState, Key,
    Modifiers, OverlayEntry, OverlayId, OverlayStack, Sense, TextAlign, ThemeId, WidgetId,
    Workspace, ZLayer,
};
use purloom_widgets::{
    draw_float_glass, draw_icon, draw_pill_button, draw_search_field, draw_select_chip,
    draw_toggle_switch, draw_well, FloatGlassOptions, Icon, PaintCtx, PillVariant, WidgetState,
};

pub const OVL_SETTINGS_MODAL: OverlayId = OverlayId(1_000_020);
pub const OVL_CRASH_RECOVERY_MODAL: OverlayId = OverlayId(1_000_021);

pub const ID_SETTINGS_BG: WidgetId = WidgetId::named("settings.modal.bg");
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
pub const ID_SETTINGS_THEME_IMPORT_JSON: WidgetId = WidgetId::named("settings.theme.import_json");
pub const ID_SETTINGS_AMBIENT_MODE: WidgetId = WidgetId::named("settings.theme.ambient");
pub const ID_SETTINGS_REDUCED_MOTION: WidgetId = WidgetId::named("settings.theme.reduced_motion");
pub const ID_SETTINGS_REDUCE_TRANSPARENCY: WidgetId =
    WidgetId::named("settings.theme.reduce_transparency");

// Extensions / CLAP tab
pub const ID_SETTINGS_CLAP_DEFAULT_PATHS: WidgetId =
    WidgetId::named("settings.clap.default_paths");
pub const ID_SETTINGS_CLAP_REMOVE_PATH_BASE: WidgetId =
    WidgetId::named("settings.clap.remove_path");
pub const ID_SETTINGS_CLAP_RESCAN: WidgetId = WidgetId::named("settings.clap.rescan");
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
            Self::General => "General",
            Self::Audio => "Audio",
            Self::Shortcuts => "Shortcuts",
            Self::Theme => "Theme",
            Self::Extensions => "Extensions / CLAP",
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
}

impl SettingsModalState {
    pub fn open_tab(&mut self, tab: SettingsTab) {
        self.open = true;
        self.tab = tab;
        self.capturing_action_id = None;
        self.scroll_y = 0.0;
    }

    pub fn close(&mut self) {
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
    Ready { slot_id: u64, generation: u64 },
    Bypassed { slot_id: u64, generation: u64 },
    Crashed {
        slot_id: u64,
        generation: u64,
        detail: String,
    },
    Quarantined { reason: String },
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
    pub shortcuts: Vec<ShortcutEntryVm>,
    // Theme
    pub active_theme: ThemeId,
    pub ambient_mode: AmbientMode,
    pub reduced_motion: bool,
    pub reduce_transparency: bool,
    // Extensions / CLAP
    pub clap_search_paths: Vec<String>,
    pub include_default_clap_paths: bool,
    pub clap_scan_summary: Option<String>,
    pub clap_plugins: Vec<ClapPluginEntryVm>,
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
            shortcuts: Vec::new(),
            active_theme: ThemeId::Day,
            ambient_mode: AmbientMode::Calm,
            reduced_motion: false,
            reduce_transparency: false,
            clap_search_paths: Vec::new(),
            include_default_clap_paths: true,
            clap_scan_summary: None,
            clap_plugins: Vec::new(),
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
    ImportCustomTheme,
    CycleAmbientMode,
    ToggleReducedMotion,
    ToggleReduceTransparency,
    ToggleDefaultClapPaths,
    RemoveClapSearchPath(usize),
    RescanClapPlugins,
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
pub struct SettingsModalLayout {
    pub win: Rect,
    pub rect: Rect,
    pub header: Rect,
    pub close_btn: Rect,
    pub tab_bar: Rect,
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
    pub theme_cards: Vec<(ThemeId, Rect)>,
    pub theme_import_btn: Option<Rect>,
    pub ambient_chip: Option<Rect>,
    pub reduced_motion_toggle: Option<Rect>,
    pub reduce_transparency_toggle: Option<Rect>,
    // Extensions / CLAP
    pub clap_default_paths_toggle: Option<Rect>,
    pub clap_remove_paths: Vec<(usize, Rect)>,
    pub clap_rescan_btn: Option<Rect>,
    pub clap_rows: Vec<ClapRowLayout>,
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
pub struct ClapRowLayout {
    pub index: usize,
    pub row_rect: Rect,
    pub action_rect: Option<Rect>,
    pub action_kind: ClapRowAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClapRowAction {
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
            row.label.to_ascii_lowercase().contains(&query)
                || row.group.to_ascii_lowercase().contains(&query)
                || row.action_id.to_ascii_lowercase().contains(&query)
                || row.binding.to_ascii_lowercase().contains(&query)
        })
        .collect()
}

/// Computes non-overlapping, clamped layout for the Settings modal on `ZLayer::Modal`.
pub fn layout_settings_modal(
    win: Rect,
    state: &SettingsModalState,
    vm: &SettingsDialogVm,
) -> SettingsModalLayout {
    let w = (win.width - 48.0).clamp(480.0, 1320.0).min(win.width.max(320.0));
    let h = (win.height - 48.0).clamp(360.0, 840.0).min(win.height.max(240.0));
    let rect = Rect::new(
        win.center().x - w * 0.5,
        win.center().y - h * 0.5,
        w,
        h,
    );
    let pad = 16.0;
    let header = Rect::new(rect.x + pad, rect.y + 10.0, rect.width - pad * 2.0, 32.0);
    let close_btn = Rect::new(header.right() - 24.0, header.center().y - 12.0, 24.0, 24.0);
    let tab_bar = Rect::new(rect.x + pad, header.bottom() + 8.0, rect.width - pad * 2.0, 30.0);
    let inner_tab_w = (tab_bar.width - 4.0).max(0.0);
    // Proportional tab widths matching label lengths so "Extensions / CLAP" never truncates.
    const TAB_WEIGHTS: [f32; 5] = [1.0, 0.9, 1.15, 0.9, 1.55];
    let total_w: f32 = TAB_WEIGHTS.iter().sum();
    let mut tab_rects = [Rect::ZERO; 5];
    let mut tx = tab_bar.x + 2.0;
    for (i, &wt) in TAB_WEIGHTS.iter().enumerate() {
        let tw = inner_tab_w * (wt / total_w);
        tab_rects[i] = Rect::new(tx, tab_bar.y + 2.0, tw, 26.0);
        tx += tw;
    }
    let footer = Rect::new(rect.x + pad, rect.bottom() - 42.0, rect.width - pad * 2.0, 30.0);
    let done_btn = Rect::new(footer.right() - 88.0, footer.center().y - 13.0, 88.0, 26.0);
    let body = Rect::new(
        rect.x + pad,
        tab_bar.bottom() + 12.0,
        rect.width - pad * 2.0,
        (footer.y - tab_bar.bottom() - 22.0).max(80.0),
    );

    let mut out = SettingsModalLayout {
        win,
        rect,
        header,
        close_btn,
        tab_bar,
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
        theme_import_btn: None,
        ambient_chip: None,
        reduced_motion_toggle: None,
        reduce_transparency_toggle: None,
        clap_default_paths_toggle: None,
        clap_remove_paths: Vec::new(),
        clap_rescan_btn: None,
        clap_rows: Vec::new(),
    };

    match state.tab {
        SettingsTab::General => {
            let row_h = 44.0;
            let gap = 8.0;
            let mut y = body.y;
            let toggle_rect = |ry: f32| Rect::new(body.right() - 48.0, ry + 11.0, 38.0, 22.0);
            let chip_rect = |ry: f32| Rect::new(body.right() - 128.0, ry + 9.0, 118.0, 26.0);

            out.autosave_toggle = Some(toggle_rect(y));
            y += row_h + gap;
            out.autosave_interval = Some(chip_rect(y));
            y += row_h + gap;
            out.recovery_toggle = Some(toggle_rect(y));
            y += row_h + gap;
            out.welcome_toggle = Some(toggle_rect(y));
            y += row_h + gap;
            if y + row_h <= body.bottom() + 2.0 {
                out.clip_fades_toggle = Some(toggle_rect(y));
            }
        }
        SettingsTab::Audio => {
            let row_h = 40.0;
            let gap = 8.0;
            let mut y = body.y;
            let right_w = 240.0_f32.min(body.width * 0.48);

            out.driver_chip = Some(Rect::new(body.right() - right_w - 10.0, y + 7.0, right_w, 26.0));
            y += row_h + gap;
            out.device_chip = Some(Rect::new(body.right() - right_w - 10.0, y + 7.0, right_w, 26.0));
            y += row_h + gap;

            // Sample rate buttons
            let sr_count = SETTINGS_SAMPLE_RATES.len() as f32;
            let sr_btn_w = ((right_w - (sr_count - 1.0) * 6.0) / sr_count).max(56.0);
            let sr_total_w = sr_btn_w * sr_count + (sr_count - 1.0) * 6.0;
            let mut sx = body.right() - 10.0 - sr_total_w;
            for &sr in SETTINGS_SAMPLE_RATES {
                out.sr_buttons.push((sr, Rect::new(sx, y + 7.0, sr_btn_w, 26.0)));
                sx += sr_btn_w + 6.0;
            }
            y += row_h + gap;

            // Buffer size buttons
            let buf_count = SETTINGS_BUFFER_SIZES.len() as f32;
            let buf_btn_w = ((right_w.max(290.0) - (buf_count - 1.0) * 5.0) / buf_count).max(46.0);
            let buf_total_w = buf_btn_w * buf_count + (buf_count - 1.0) * 5.0;
            let mut bx = body.right() - 10.0 - buf_total_w;
            for &buf in SETTINGS_BUFFER_SIZES {
                out.buf_buttons.push((buf, Rect::new(bx, y + 7.0, buf_btn_w, 26.0)));
                bx += buf_btn_w + 5.0;
            }
            y += row_h + gap;

            // Metronome volume, mute, routing, count-in
            let mute_w = 58.0;
            let step_w = 24.0;
            let rx = body.right() - 10.0;
            out.met_mute = Some(Rect::new(rx - mute_w, y + 7.0, mute_w, 26.0));
            out.met_vol_up = Some(Rect::new(rx - mute_w - 6.0 - step_w, y + 7.0, step_w, 26.0));
            out.met_vol_down = Some(Rect::new(
                rx - mute_w - 6.0 - step_w - 68.0 - step_w,
                y + 7.0,
                step_w,
                26.0,
            ));
            y += row_h + gap;

            if y + row_h <= body.bottom() + 2.0 {
                let half_ctrl = 112.0;
                out.count_in = Some(Rect::new(rx - half_ctrl, y + 7.0, half_ctrl, 26.0));
                out.met_routing = Some(Rect::new(
                    rx - half_ctrl * 2.0 - 8.0,
                    y + 7.0,
                    half_ctrl,
                    26.0,
                ));
                y += row_h + gap;
            }
            if y + row_h <= body.bottom() + 2.0 {
                out.dag_workers = Some(Rect::new(rx - 96.0, y + 7.0, 96.0, 26.0));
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
            out.shortcut_reset_all = Some(Rect::new(body.right() - 100.0, body.y + 1.0, 100.0, 26.0));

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
            let row_h = 30.0;
            let max_rows = ((body.bottom() - list_top) / row_h).floor().max(0.0) as usize;
            let filtered = filtered_shortcuts(vm, state);
            let scroll_skip = (state.scroll_y.max(0.0) / row_h).floor() as usize;
            let start = scroll_skip.min(filtered.len().saturating_sub(max_rows));
            for (vis_idx, row) in filtered.iter().skip(start).take(max_rows).enumerate() {
                let ry = list_top + vis_idx as f32 * row_h;
                let row_rect = Rect::new(body.x, ry, body.width, row_h - 2.0);
                let reset_rect = row.customized.then(|| {
                    Rect::new(row_rect.right() - 56.0, row_rect.y + 3.0, 52.0, 22.0)
                });
                let rebind_right = reset_rect.map_or(row_rect.right() - 4.0, |r| r.x - 6.0);
                let rebind_rect = Rect::new(rebind_right - 122.0, row_rect.y + 3.0, 122.0, 22.0);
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
            let gap = 10.0;
            let count = ThemeId::ALL.len().max(1) as f32;
            let card_w = (body.width - gap * (count - 1.0)) / count;
            let card_h = 96.0;
            for (i, &tid) in ThemeId::ALL.iter().enumerate() {
                let cx = body.x + i as f32 * (card_w + gap);
                out.theme_cards
                    .push((tid, Rect::new(cx, body.y, card_w, card_h)));
            }
            let mut y = body.y + card_h + 14.0;
            let row_h = 40.0;
            out.theme_import_btn = Some(Rect::new(body.right() - 166.0, y + 7.0, 156.0, 26.0));
            y += row_h + 8.0;
            out.ambient_chip = Some(Rect::new(body.right() - 150.0, y + 7.0, 140.0, 26.0));
            y += row_h + 8.0;
            out.reduced_motion_toggle =
                Some(Rect::new(body.right() - 48.0, y + 9.0, 38.0, 22.0));
            y += row_h + 8.0;
            if y + row_h <= body.bottom() + 2.0 {
                out.reduce_transparency_toggle =
                    Some(Rect::new(body.right() - 48.0, y + 9.0, 38.0, 22.0));
            }
        }
        SettingsTab::Extensions => {
            let mut y = body.y;
            let header_row_h = 34.0;
            out.clap_default_paths_toggle =
                Some(Rect::new(body.x, y + 6.0, 220.0, 22.0));
            out.clap_rescan_btn =
                Some(Rect::new(body.right() - 154.0, y + 4.0, 154.0, 26.0));
            y += header_row_h + 6.0;

            // Up to 2 visible custom search path chips
            let path_h = 24.0;
            for (idx, _) in vm.clap_search_paths.iter().take(2).enumerate() {
                out.clap_remove_paths.push((
                    idx,
                    Rect::new(body.right() - 28.0, y + 2.0, 22.0, path_h - 4.0),
                ));
                y += path_h + 4.0;
            }

            // Summary strip
            y += 28.0 + 8.0;

            let row_h = 34.0;
            let max_rows = ((body.bottom() - y) / row_h).floor().max(0.0) as usize;
            for (idx, plugin) in vm.clap_plugins.iter().take(max_rows).enumerate() {
                let ry = y + idx as f32 * row_h;
                let row_rect = Rect::new(body.x, ry, body.width, row_h - 3.0);
                let (action_kind, btn_w) = match &plugin.status {
                    ClapPluginStatusVm::Crashed { slot_id, .. }
                    | ClapPluginStatusVm::Bypassed { slot_id, .. } => {
                        (ClapRowAction::ReloadWorker(*slot_id), 108.0)
                    }
                    ClapPluginStatusVm::Quarantined { .. } => {
                        (ClapRowAction::Unquarantine(plugin.path.clone()), 108.0)
                    }
                    ClapPluginStatusVm::Verified | ClapPluginStatusVm::Ready { .. } => {
                        (ClapRowAction::None, 0.0)
                    }
                };
                let action_rect = (btn_w > 0.0).then(|| {
                    Rect::new(row_rect.right() - btn_w - 6.0, row_rect.y + 4.0, btn_w, 23.0)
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
        OverlayEntry::new(OVL_SETTINGS_MODAL, ZLayer::Modal, layout.rect).dismiss(Dismiss::ESC_ONLY),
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
        add_btn(ID_SETTINGS_SHORTCUT_SCOPE_BASE.child(scope_idx as u64), r, hits);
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

    for (idx, &(_, r)) in layout.theme_cards.iter().enumerate() {
        add_btn(ID_SETTINGS_THEME_CARD_BASE.child(idx as u64), r, hits);
    }
    if let Some(r) = layout.theme_import_btn {
        add_btn(ID_SETTINGS_THEME_IMPORT_JSON, r, hits);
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

    if let Some(r) = layout.clap_default_paths_toggle {
        add_btn(ID_SETTINGS_CLAP_DEFAULT_PATHS, r, hits);
    }
    for &(idx, r) in &layout.clap_remove_paths {
        add_btn(ID_SETTINGS_CLAP_REMOVE_PATH_BASE.child(idx as u64), r, hits);
    }
    if let Some(r) = layout.clap_rescan_btn {
        add_btn(ID_SETTINGS_CLAP_RESCAN, r, hits);
    }
    for row in &layout.clap_rows {
        if let Some(ar) = row.action_rect {
            let wid = match row.action_kind {
                ClapRowAction::ReloadWorker(_) => ID_SETTINGS_CLAP_RELOAD_BASE.child(row.index as u64),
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
        return Some(SettingsUiAction::ToggleAutoRecovery(!vm.auto_recovery_enabled));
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
            return Some(SettingsUiAction::BeginShortcutCapture(row.action_id.clone()));
        }
        if id == ID_SETTINGS_SHORTCUT_RESET_BASE.child(row.index as u64) {
            if state.capturing_action_id.as_deref() == Some(row.action_id.as_str()) {
                state.capturing_action_id = None;
            }
            return Some(SettingsUiAction::ResetShortcut(row.action_id.clone()));
        }
    }
    for (idx, &(tid, _)) in layout.theme_cards.iter().enumerate() {
        if id == ID_SETTINGS_THEME_CARD_BASE.child(idx as u64) {
            return Some(SettingsUiAction::SetTheme(tid));
        }
    }
    if id == ID_SETTINGS_THEME_IMPORT_JSON {
        return Some(SettingsUiAction::ImportCustomTheme);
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
    if id == ID_SETTINGS_CLAP_DEFAULT_PATHS {
        return Some(SettingsUiAction::ToggleDefaultClapPaths);
    }
    for &(idx, _) in &layout.clap_remove_paths {
        if id == ID_SETTINGS_CLAP_REMOVE_PATH_BASE.child(idx as u64) {
            return Some(SettingsUiAction::RemoveClapSearchPath(idx));
        }
    }
    if id == ID_SETTINGS_CLAP_RESCAN {
        return Some(SettingsUiAction::RescanClapPlugins);
    }
    for row in &layout.clap_rows {
        match &row.action_kind {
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
    };
    draw_float_glass(layout.rect, card_opts, pal, ctx.craft, ctx.cmds);

    // Header
    let gear_r = Rect::new(
        layout.header.x,
        layout.header.center().y - 7.0,
        14.0,
        14.0,
    );
    draw_icon(Icon::Gear, gear_r, pal.sub, ctx.cmds);
    ctx.text.draw_label(
        "Preferences & Settings",
        &type_scale::LABEL_13.with_weight(600),
        Rect::new(
            gear_r.right() + 8.0,
            layout.header.y,
            200.0,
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
            gear_r.right() + 186.0,
            layout.header.y,
            (layout.close_btn.x - gear_r.right() - 196.0).max(0.0),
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

    // Tabs (painted directly into `layout.tab_rects` for exact hit/paint parity)
    ctx.cmds.push(Command::RoundedRect {
        rect: layout.tab_bar,
        radii: [radius::CONTROL + 1.0; 4],
        fill: pal.sheet_2,
        border_width: 1.0,
        border_color: pal.line.with_alpha(0.75),
    });
    for (idx, (&tab, &tr)) in SettingsTab::ALL.iter().zip(layout.tab_rects.iter()).enumerate() {
        let wid = ID_SETTINGS_TAB_BASE.child(idx as u64);
        let active = tab == state.tab;
        let hovered = input.hovered() == Some(wid);
        let pressed = input.is_pressed(wid);
        if active || pressed || hovered {
            ctx.cmds.push(Command::RoundedRect {
                rect: tr,
                radii: [radius::CONTROL; 4],
                fill: if active {
                    pal.raised
                } else if pressed {
                    pal.sheet_3
                } else {
                    pal.sheet_3.with_alpha(0.75)
                },
                border_width: if active { 1.0 } else { 0.0 },
                border_color: if active { pal.line_strong } else { Color::TRANSPARENT },
            });
        }
        ctx.text.draw_label(
            tab.label(),
            if active {
                &type_scale::LABEL_12
            } else {
                &type_scale::BODY_12
            },
            tr.inflate_xy(-4.0, 0.0),
            TextAlign::Center,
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
    let hint_text = if state.capturing_action_id.is_some() {
        "Press any key combination to rebind, or Esc to cancel capture"
    } else {
        "Changes apply immediately · Esc to close"
    };
    ctx.text.draw_label(
        hint_text,
        &type_scale::SMALL_10_5,
        Rect::new(
            layout.footer.x,
            layout.footer.y,
            (layout.done_btn.x - layout.footer.x - 10.0).max(40.0),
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
        Some("Done"),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_SETTINGS_DONE, input),
    );
}

fn paint_setting_row_frame(ctx: &mut PaintCtx<'_>, rect: Rect) {
    draw_well(rect, radius::CARD, Some(ctx.palette.sheet), ctx.palette, ctx.cmds);
}

fn paint_row_labels(ctx: &mut PaintCtx<'_>, row: Rect, title: &str, subtitle: &str, right_limit: f32) {
    let pal = ctx.palette;
    let w = (right_limit - row.x - 18.0).max(40.0);
    ctx.text.draw_label(
        title,
        &type_scale::LABEL_12,
        Rect::new(row.x + 12.0, row.y + 4.0, w, 17.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        subtitle,
        &type_scale::SMALL_10_5,
        Rect::new(row.x + 12.0, row.y + 21.0, w, 15.0),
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
    let row_h = 44.0;
    let gap = 8.0;
    let mut y = layout.body.y;

    if let Some(tr) = layout.autosave_toggle {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Auto-Save Recovery Checkpoints",
            "Periodically stage atomic project snapshots under .purloom-recovery/",
            tr.x,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.autosave_enabled { 1.0 } else { 0.0 },
            Some(pal.run),
            WidgetState::from_input(ID_SETTINGS_AUTOSAVE_TOGGLE, input),
        );
        y += row_h + gap;
    }

    if let Some(cr) = layout.autosave_interval {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Checkpoint Interval",
            "Click to cycle between 30s, 60s, 120s, and 300s",
            cr.x,
        );
        let lbl = format!("Every {} s", vm.autosave_interval_secs);
        draw_select_chip(
            ctx,
            cr,
            &lbl,
            WidgetState::from_input(ID_SETTINGS_AUTOSAVE_INTERVAL, input),
        );
        y += row_h + gap;
    }

    if let Some(tr) = layout.recovery_toggle {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Crash Recovery Prompt on Startup",
            "Verify BLAKE3 journal integrity and offer session recovery after unclean exit",
            tr.x,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.auto_recovery_enabled { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_RECOVERY_TOGGLE, input),
        );
        y += row_h + gap;
    }

    if let Some(tr) = layout.welcome_toggle {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Show Starter Workspace on Launch",
            "Open a clean starter project when launched without a folder argument",
            tr.x,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.welcome_on_startup { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_WELCOME_TOGGLE, input),
        );
        y += row_h + gap;
    }

    if let Some(tr) = layout.clip_fades_toggle {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        let sub = format!(
            "Click-free {:.1} ms anti-pop edge fades on new/trimmed audio clips",
            vm.default_fade_ms
        );
        paint_row_labels(ctx, row, "Default Audio Clip Edge Fades", &sub, tr.x);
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
    let row_h = 40.0;
    let gap = 8.0;
    let mut y = layout.body.y;

    if let Some(dr) = layout.driver_chip {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Audio Driver / Backend",
            "Switch active host audio API",
            dr.x,
        );
        draw_select_chip(
            ctx,
            dr,
            &vm.driver_name,
            WidgetState::from_input(ID_SETTINGS_AUDIO_DRIVER, input),
        );
        y += row_h + gap;
    }

    if let Some(dev_r) = layout.device_chip {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Output Device",
            "Hardware output endpoint",
            dev_r.x,
        );
        draw_select_chip(
            ctx,
            dev_r,
            &vm.output_device,
            WidgetState::from_input(ID_SETTINGS_AUDIO_DEVICE, input),
        );
        y += row_h + gap;
    }

    if let Some((_, first_sr)) = layout.sr_buttons.first() {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Sample Rate",
            "Engine DSP & project preferred rate",
            first_sr.x,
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
        y += row_h + gap;
    }

    if let Some((_, first_buf)) = layout.buf_buttons.first() {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        let lat_sub = format!("Buffer latency: {:.2} ms", vm.latency_ms);
        paint_row_labels(ctx, row, "Buffer Size (Samples)", &lat_sub, first_buf.x);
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
        y += row_h + gap;
    }

    if let (Some(down), Some(up), Some(mute)) =
        (layout.met_vol_down, layout.met_vol_up, layout.met_mute)
    {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Metronome Level",
            "Audio-thread synthesized click level",
            down.x,
        );
        draw_pill_button(
            ctx,
            down,
            None,
            Some(Icon::Minus),
            PillVariant::Neutral,
            WidgetState::from_input(ID_SETTINGS_METRONOME_VOL_DOWN, input),
        );
        let readout_r = Rect::new(down.right() + 4.0, row.y + 7.0, (up.x - down.right() - 8.0).max(32.0), 26.0);
        draw_well(readout_r, radius::CONTROL, None, pal, ctx.cmds);
        let vol_lbl = if vm.metronome_muted {
            "Muted".to_owned()
        } else {
            format!("{:+.0} dB", vm.metronome_volume_db)
        };
        ctx.text.draw_label(
            &vol_lbl,
            &type_scale::READOUT_11,
            readout_r,
            TextAlign::Center,
            if vm.metronome_muted { pal.muted } else { pal.ink },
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
            Some(if vm.metronome_muted { "Muted" } else { "Mute" }),
            None,
            PillVariant::Tinted(pal.record),
            WidgetState::from_input(ID_SETTINGS_METRONOME_MUTE, input).active(vm.metronome_muted),
        );
        y += row_h + gap;
    }

    if let (Some(routing), Some(count_in)) = (layout.met_routing, layout.count_in) {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Metronome Routing & Count-In",
            "Pre-roll bars before recording & cue output bus",
            routing.x,
        );
        draw_select_chip(
            ctx,
            routing,
            &vm.metronome_routing,
            WidgetState::from_input(ID_SETTINGS_METRONOME_ROUTING, input),
        );
        let count_lbl = match vm.count_in_bars {
            0 => "Count-In: Off".to_owned(),
            1 => "Count-In: 1 Bar".to_owned(),
            n => format!("Count-In: {n} Bars"),
        };
        draw_select_chip(
            ctx,
            count_in,
            &count_lbl,
            WidgetState::from_input(ID_SETTINGS_COUNT_IN, input),
        );
        y += row_h + gap;
    }

    if let Some(dag_r) = layout.dag_workers {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "DAG Parallel Workers",
            "Deterministic track/device worker pool size",
            dag_r.x,
        );
        let lbl = format!("{} workers", vm.dag_workers);
        draw_select_chip(
            ctx,
            dag_r,
            &lbl,
            WidgetState::from_input(ID_SETTINGS_DAG_WORKERS, input),
        );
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
            "Search commands or keys (e.g. Play, Ctrl+S)...",
            WidgetState::from_input(ID_SETTINGS_SHORTCUT_SEARCH, input).focused(focused),
        );
    }
    if let Some(rr) = layout.shortcut_reset_all {
        draw_pill_button(
            ctx,
            rr,
            Some("Reset All"),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_SETTINGS_SHORTCUT_RESET_ALL, input),
        );
    }
    for &(scope_idx, sr) in &layout.shortcut_scopes {
        let lbl = SHORTCUT_SCOPES.get(scope_idx).copied().unwrap_or("All");
        draw_pill_button(
            ctx,
            sr,
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_SETTINGS_SHORTCUT_SCOPE_BASE.child(scope_idx as u64), input)
                .active(state.shortcut_scope == scope_idx),
        );
    }

    let filtered = filtered_shortcuts(vm, state);
    if layout.shortcut_rows.is_empty() {
        let empty_r = Rect::new(layout.body.x, layout.body.y + 80.0, layout.body.width, 40.0);
        ctx.text.draw_label(
            "No shortcuts match the current filter.",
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
        draw_well(
            r_lay.row_rect,
            radius::CONTROL,
            Some(if capturing {
                pal.select.with_alpha(0.10)
            } else {
                pal.sheet
            }),
            pal,
            ctx.cmds,
        );
        let text_w = (r_lay.rebind_rect.x - r_lay.row_rect.x - 16.0).max(40.0);
        let title = if let Some(conflict) = &entry.conflict {
            format!("{}  [{}]", entry.label, conflict)
        } else {
            format!("{}  ·  {}", entry.label, entry.scope)
        };
        ctx.text.draw_label(
            &title,
            &type_scale::BODY_12,
            Rect::new(r_lay.row_rect.x + 10.0, r_lay.row_rect.y, text_w, r_lay.row_rect.height),
            TextAlign::Start,
            if entry.conflict.is_some() { pal.record } else { pal.ink },
            ctx.cmds,
        );

        let bind_label = if capturing {
            "Press key..."
        } else if entry.binding.is_empty() {
            "Unbound"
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
                Some("Reset"),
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

fn paint_theme_tab(
    ctx: &mut PaintCtx<'_>,
    layout: &SettingsModalLayout,
    vm: &SettingsDialogVm,
    ws: &Workspace,
    input: &InputState,
) {
    let pal = ctx.palette;
    for (idx, &(tid, cr)) in layout.theme_cards.iter().enumerate() {
        let wid = ID_SETTINGS_THEME_CARD_BASE.child(idx as u64);
        let active = vm.active_theme == tid || ws.theme == tid;
        let hovered = input.hovered() == Some(wid);
        let theme_pal = tid.palette();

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
        let swatch_strip = Rect::new(cr.x + 8.0, cr.y + 8.0, cr.width - 16.0, 34.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: swatch_strip,
            radii: [radius::CHIP; 4],
            fill: theme_pal.desk,
            border_width: 1.0,
            border_color: theme_pal.line,
        });
        let accent_dot = Rect::new(swatch_strip.x + 6.0, swatch_strip.y + 9.0, 16.0, 16.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: accent_dot,
            radii: [radius::CHIP; 4],
            fill: theme_pal.primary,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        let sel_dot = Rect::new(accent_dot.right() + 6.0, swatch_strip.y + 9.0, 16.0, 16.0);
        ctx.cmds.push(Command::RoundedRect {
            rect: sel_dot,
            radii: [radius::CHIP; 4],
            fill: theme_pal.select,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        });
        ctx.text.draw_label(
            tid.name(),
            &type_scale::LABEL_12,
            Rect::new(cr.x + 8.0, swatch_strip.bottom() + 8.0, cr.width - 16.0, 18.0),
            TextAlign::Start,
            theme_pal.ink,
            ctx.cmds,
        );
        let sub = if active { "Active" } else { "Select" };
        ctx.text.draw_label(
            sub,
            &type_scale::CAPTION_10,
            Rect::new(cr.x + 8.0, swatch_strip.bottom() + 26.0, cr.width - 16.0, 14.0),
            TextAlign::Start,
            if active { theme_pal.select } else { theme_pal.muted },
            ctx.cmds,
        );
    }

    let mut y = layout.body.y + 96.0 + 14.0;
    let row_h = 40.0;
    if let Some(ir) = layout.theme_import_btn {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        let subtitle = if let Some(custom_name) = ws.custom_theme_name.as_deref() {
            format!("Active custom JSON palette: {custom_name}")
        } else {
            "Load an external Palette JSON theme file (e.g. anodized_aluminum.json)".to_owned()
        };
        paint_row_labels(ctx, row, "Custom Theme JSON", &subtitle, ir.x);
        draw_pill_button(
            ctx,
            ir,
            Some("Import JSON Theme"),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_SETTINGS_THEME_IMPORT_JSON, input),
        );
        y += row_h + 8.0;
    }
    if let Some(ar) = layout.ambient_chip {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Ambient Desk Backdrop",
            "Calm ocean motion on Tide, static procedural paper/metal on other themes",
            ar.x,
        );
        let lbl = match vm.ambient_mode {
            AmbientMode::Off => "Off",
            AmbientMode::Static => "Static",
            AmbientMode::Calm => "Calm",
        };
        draw_select_chip(
            ctx,
            ar,
            lbl,
            WidgetState::from_input(ID_SETTINGS_AMBIENT_MODE, input),
        );
        y += row_h + 8.0;
    }

    if let Some(tr) = layout.reduced_motion_toggle {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Reduce Motion",
            "Use instant transitions instead of spring animations",
            tr.x,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.reduced_motion { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_REDUCED_MOTION, input),
        );
        y += row_h + 8.0;
    }

    if let Some(tr) = layout.reduce_transparency_toggle {
        let row = Rect::new(layout.body.x, y, layout.body.width, row_h);
        paint_setting_row_frame(ctx, row);
        paint_row_labels(
            ctx,
            row,
            "Reduce Transparency",
            "Force solid opaque surfaces on all floating Peeks and popovers",
            tr.x,
        );
        draw_toggle_switch(
            ctx,
            tr,
            if vm.reduce_transparency { 1.0 } else { 0.0 },
            Some(pal.select),
            WidgetState::from_input(ID_SETTINGS_REDUCE_TRANSPARENCY, input),
        );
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

    if let Some(def_r) = layout.clap_default_paths_toggle {
        pur_draw_default_paths_row(ctx, def_r, vm.include_default_clap_paths, input);
    }
    if let Some(rescan_r) = layout.clap_rescan_btn {
        draw_pill_button(
            ctx,
            rescan_r,
            Some("Rescan CLAP Plugins"),
            Some(Icon::Search),
            PillVariant::Primary,
            WidgetState::from_input(ID_SETTINGS_CLAP_RESCAN, input),
        );
    }
    y += 40.0;

    for &(idx, rem_r) in &layout.clap_remove_paths {
        let path_row = Rect::new(layout.body.x, y, layout.body.width, 24.0);
        draw_well(path_row, radius::CONTROL, Some(pal.sheet), pal, ctx.cmds);
        let path_txt = vm
            .clap_search_paths
            .get(idx)
            .map_or("", String::as_str);
        ctx.text.draw_label(
            path_txt,
            &type_scale::MONO_10_5,
            Rect::new(path_row.x + 8.0, path_row.y, (rem_r.x - path_row.x - 14.0).max(40.0), path_row.height),
            TextAlign::Start,
            pal.sub,
            ctx.cmds,
        );
        draw_pill_button(
            ctx,
            rem_r,
            None,
            Some(Icon::Close),
            PillVariant::Ghost,
            WidgetState::from_input(ID_SETTINGS_CLAP_REMOVE_PATH_BASE.child(idx as u64), input),
        );
        y += 28.0;
    }

    let summary_r = Rect::new(layout.body.x, y, layout.body.width, 28.0);
    draw_well(summary_r, radius::CONTROL, Some(pal.sheet_2), pal, ctx.cmds);
    let summary_text = vm.clap_scan_summary.as_deref().unwrap_or(
        "Out-of-process CLAP 1.2 scanner & generation-fenced worker supervisor ready",
    );
    ctx.text.draw_label(
        summary_text,
        &type_scale::SMALL_10_5,
        summary_r.inflate_xy(-10.0, 0.0),
        TextAlign::Start,
        pal.sub,
        ctx.cmds,
    );

    if layout.clap_rows.is_empty() {
        let empty_r = Rect::new(
            layout.body.x,
            summary_r.bottom() + 24.0,
            layout.body.width,
            32.0,
        );
        ctx.text.draw_label(
            "No CLAP plugins scanned or quarantined yet. Click 'Rescan CLAP Plugins' to probe.",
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
        draw_well(r_lay.row_rect, radius::CONTROL, Some(pal.sheet), pal, ctx.cmds);
        let (badge_col, status_txt) = match &plugin.status {
            ClapPluginStatusVm::Verified => (pal.run, "Verified".to_owned()),
            ClapPluginStatusVm::Ready { generation, .. } => {
                (pal.run, format!("Worker Ready (gen {})", generation))
            }
            ClapPluginStatusVm::Bypassed { generation, .. } => {
                (pal.playhead, format!("Auto-Bypassed (gen {})", generation))
            }
            ClapPluginStatusVm::Crashed {
                generation, detail, ..
            } => (
                pal.record,
                format!("Crashed (gen {}): {}", generation, detail),
            ),
            ClapPluginStatusVm::Quarantined { reason } => {
                (pal.record, format!("Quarantined: {reason}"))
            }
        };
        ctx.cmds.push(Command::Circle {
            center: Point::new(r_lay.row_rect.x + 12.0, r_lay.row_rect.center().y),
            radius: 3.5,
            color: badge_col,
        });
        let right_edge = r_lay
            .action_rect
            .map_or(r_lay.row_rect.right() - 8.0, |a| a.x - 8.0);
        let info_w = (right_edge - r_lay.row_rect.x - 24.0).max(40.0);
        let label = format!("{} ({}) · {}", plugin.name, plugin.vendor, status_txt);
        ctx.text.draw_label(
            &label,
            &type_scale::BODY_12,
            Rect::new(
                r_lay.row_rect.x + 22.0,
                r_lay.row_rect.y,
                info_w,
                r_lay.row_rect.height,
            ),
            TextAlign::Start,
            if matches!(
                plugin.status,
                ClapPluginStatusVm::Crashed { .. } | ClapPluginStatusVm::Quarantined { .. }
            ) {
                pal.record
            } else {
                pal.ink
            },
            ctx.cmds,
        );
        if let Some(ar) = r_lay.action_rect {
            match r_lay.action_kind {
                ClapRowAction::ReloadWorker(_) => draw_pill_button(
                    ctx,
                    ar,
                    Some("Reload Worker"),
                    None,
                    PillVariant::Tinted(pal.record),
                    WidgetState::from_input(
                        ID_SETTINGS_CLAP_RELOAD_BASE.child(r_lay.index as u64),
                        input,
                    ),
                ),
                ClapRowAction::Unquarantine(_) => draw_pill_button(
                    ctx,
                    ar,
                    Some("Unquarantine"),
                    None,
                    PillVariant::Neutral,
                    WidgetState::from_input(
                        ID_SETTINGS_CLAP_UNQUARANTINE_BASE.child(r_lay.index as u64),
                        input,
                    ),
                ),
                ClapRowAction::None => {}
            }
        }
    }
}

fn pur_draw_default_paths_row(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    checked: bool,
    input: &InputState,
) {
    purloom_widgets::draw_checkbox(
        ctx,
        rect,
        checked,
        Some("Include default OS CLAP paths"),
        WidgetState::from_input(ID_SETTINGS_CLAP_DEFAULT_PATHS, input),
    );
}

/// Computes layout for the Crash Recovery Startup Modal (`Recover Last Session` / `Discard Recovery`).
pub fn layout_crash_recovery_modal(
    win: Rect,
    vm: &CrashRecoveryPromptVm,
) -> CrashRecoveryModalLayout {
    let w = (win.width - 48.0).clamp(360.0, 500.0).min(win.width.max(300.0));
    let h = 232.0_f32.min((win.height - 32.0).max(180.0));
    let rect = Rect::new(win.center().x - w * 0.5, win.center().y - h * 0.5, w, h);
    let pad = 18.0;
    let header = Rect::new(rect.x + pad, rect.y + 14.0, rect.width - pad * 2.0, 26.0);
    let btn_y = rect.bottom() - 42.0;
    let recover_btn = vm.corrupted_reason.is_none().then(|| {
        Rect::new(rect.right() - pad - 154.0, btn_y, 154.0, 28.0)
    });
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
        HitRegion::new(ID_RECOVERY_DISCARD, layout.discard_btn, Sense::CLICK | Sense::FOCUS)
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
    ctx.text.draw_label(
        if vm.corrupted_reason.is_some() {
            "Corrupted Crash Recovery Journal"
        } else {
            "Recover Unsaved Session?"
        },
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
    let line1 = format!(
        "Project: {}  ·  Revision {}",
        vm.project_title, vm.revision
    );
    ctx.text.draw_label(
        &line1,
        &type_scale::LABEL_12,
        Rect::new(inner.x, inner.y, inner.width, 18.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let line2 = if let Some(reason) = &vm.corrupted_reason {
        format!("Integrity check failed: {reason}")
    } else {
        format!(
            "Snapshot: {} ({}) — BLAKE3 verified",
            vm.checkpoint_file, vm.timestamp_label
        )
    };
    ctx.text.draw_label(
        &line2,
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
    ctx.text.draw_label(
        &vm.project_path,
        &type_scale::MONO_10_5,
        Rect::new(inner.x, inner.y + 50.0, inner.width, 16.0),
        TextAlign::Start,
        pal.muted,
        ctx.cmds,
    );

    draw_pill_button(
        ctx,
        layout.discard_btn,
        Some("Discard Recovery"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_RECOVERY_DISCARD, input),
    );
    if let Some(rr) = layout.recover_btn {
        draw_pill_button(
            ctx,
            rr,
            Some("Recover Last Session"),
            None,
            PillVariant::Primary,
            WidgetState::from_input(ID_RECOVERY_RECOVER, input),
        );
    }
}

/// Computes layout for the inline CLAP Plugin Crash Banner (`Plugin X crashed — Reload | Bypass | Details`).
pub fn layout_clap_crash_banner(area: Rect, vm: &ClapCrashBannerVm) -> ClapCrashBannerLayout {
    let h = if vm.details_open { 74.0 } else { 34.0 };
    let rect = Rect::new(area.x + 8.0, area.y + 6.0, (area.width - 16.0).max(240.0), h);
    let top_row_y = rect.y + 5.0;
    let dismiss_btn = Rect::new(rect.right() - 28.0, top_row_y, 22.0, 24.0);
    let details_btn = Rect::new(dismiss_btn.x - 70.0, top_row_y, 64.0, 24.0);
    let bypass_btn = Rect::new(details_btn.x - 70.0, top_row_y, 64.0, 24.0);
    let reload_btn = Rect::new(bypass_btn.x - 74.0, top_row_y, 68.0, 24.0);
    let details_rect = vm.details_open.then(|| {
        Rect::new(rect.x + 12.0, rect.y + 34.0, (rect.width - 24.0).max(40.0), 32.0)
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
            ],
            clap_search_paths: vec![r"C:\Program Files\Common Files\CLAP".to_owned()],
            clap_plugins: vec![
                ClapPluginEntryVm {
                    stable_id: "org.surge.synth".to_owned(),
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
    fn settings_modal_clicks_and_shortcut_capture_behave_accurately() {
        let vm = sample_vm();
        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let mut state = SettingsModalState::default();
        state.open_tab(SettingsTab::Audio);
        let layout = layout_settings_modal(win, &state, &vm);

        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_AUDIO_SR_BASE.child(2), &mut state, &layout, &vm),
            Some(SettingsUiAction::SetSampleRate(96_000))
        );
        assert_eq!(
            handle_settings_modal_click(ID_SETTINGS_AUDIO_BUF_BASE.child(0), &mut state, &layout, &vm),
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
            Some(SettingsUiAction::BeginShortcutCapture("quantize".to_owned()))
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
    fn crash_recovery_and_clap_banner_clicks_and_hits_work() {
        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let rec_vm = CrashRecoveryPromptVm {
            open: true,
            project_title: "Midnight".to_owned(),
            project_path: r"D:\Projects\Midnight".to_owned(),
            revision: 42,
            timestamp_label: "just now".to_owned(),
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
}
