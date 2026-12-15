//! Top-level `V2Workbench` composing all 4 regions + Taffy layout + same-frame hit/input
//! dispatch + `OverlayStack` + `HighFreqOverlay` (playhead & live meters) -> `FrameScene`.

#[path = "shell_clicks/mod.rs"]
mod clicks;
#[path = "shell_dispatch/mod.rs"]
mod dispatch;
#[path = "track_rename.rs"]
mod track_rename;

use std::sync::Arc;

use purloom_gfx::{
    Color, Command, FrameScene, HighFreqOverlay, Mask, MotionPolicy, Point, Rect, Scene, SpringSpec,
};
use purloom_ui_core::layout::sty::{self, StyleExt};
use purloom_ui_core::{
    paper_grain_mask, place_popover, radius, space, springs, type_scale, AmbientClock, AmbientMode,
    AnimKey, ClayBudget, ClipHue, CursorIcon, Dismiss, HitRegion, HitStack, InputEvent, InputState,
    Key, LayoutTree, Modifiers, OverlayEntry, OverlayId, OverlayStack, Palette, PeekState,
    PeekTarget, Sense, Side, SpringClock, TextAlign, TextEngine, ThemeId, TransportMood, UiEvent,
    WidgetId, Workspace, WorkspaceMsg, ZLayer,
};
use purloom_widgets::{
    clip_picker_palette, draw_color_picker_popover, draw_float_glass, draw_icon, draw_pill_button,
    draw_sheet, draw_splitter, draw_well, FloatGlassOptions, Icon, Orientation, PaintCtx,
    PillVariant, WidgetState,
};

use crate::arranger;
use crate::comping;
use crate::device_dock::{
    self, ClipDockState, DockLayout, ModulatorDockState, ModulatorSlotKind, CLIP_WARP_MODES,
};
use crate::footer::{self, FooterLayout, FOOTER_H};
use crate::inspector::{self, InspectorHits};
use crate::peek::{self, PeekLayout};
use crate::piano_roll;
use crate::sidebar;
use crate::snapshot::UnsavedChoice;
use crate::snapshot::{ClipKindVm, ControlPhase, StudioViewModel, TrackKindVm, V2Action, ViewMode};
use crate::topbar::{self, TopBarAutoMode, TopBarLayout, TOPBAR_H};
use dispatch::ActiveDrag;

pub(crate) const ID_SPLIT_LEFT: WidgetId = WidgetId::named("shell.split.left");
pub(crate) const ID_SPLIT_RIGHT: WidgetId = WidgetId::named("shell.split.right");
pub(crate) const ID_SPLIT_BOTTOM: WidgetId = WidgetId::named("shell.split.bottom");
pub(crate) const ID_POPOVER_BG: WidgetId = WidgetId::named("shell.popover.bg");
pub(crate) const ID_MENU_ITEM_BASE: WidgetId = WidgetId::named("shell.popover.item");
pub(crate) const ID_WAV_RATE_ITEM_BASE: WidgetId = WidgetId::named("shell.export.wav.rate");
pub(crate) const ID_COLOR_SWATCH_BASE: WidgetId = WidgetId::named("shell.color.swatch");
pub(crate) const ID_COLOR_APPLY_TRACK: WidgetId = WidgetId::named("shell.color.apply_track");
pub(crate) const ID_COLOR_DEFAULT: WidgetId = WidgetId::named("shell.color.default");
pub(crate) const ID_TOAST_DISMISS: WidgetId = WidgetId::named("shell.toast.dismiss");
pub(crate) const ID_PEEK_XFADE_LEN: WidgetId = WidgetId::named("peek.xfade.len");
pub(crate) const ID_MOD_MAP_DONE: WidgetId = WidgetId::named("shell.mod_map.done");
pub(crate) const ID_CLAP_BANNER_RELOAD: WidgetId = WidgetId::named("shell.clap_banner.reload");
pub(crate) const ID_CLAP_BANNER_DISMISS: WidgetId = WidgetId::named("shell.clap_banner.dismiss");
const UNSAVED_SAVE: WidgetId = WidgetId::named("shell.unsaved.save");
const UNSAVED_DISCARD: WidgetId = WidgetId::named("shell.unsaved.discard");
const UNSAVED_CANCEL: WidgetId = WidgetId::named("shell.unsaved.cancel");
const LEAVE_TEMPORARY_INSERTS: WidgetId = WidgetId::named("shell.temporary-inserts.leave");
pub(crate) const ID_DIALOG_CLOSE: WidgetId = WidgetId::named("shell.dialog.close");
pub(crate) const ID_DIALOG_PRIMARY: WidgetId = WidgetId::named("shell.dialog.primary");
pub(crate) const ID_DIALOG_SECONDARY: WidgetId = WidgetId::named("shell.dialog.secondary");
pub(crate) const ID_COMMAND_BAR_BG: WidgetId = WidgetId::named("shell.command_bar.bg");
pub(crate) const ID_COMMAND_BAR_INPUT: WidgetId = WidgetId::named("shell.command_bar.input");
pub(crate) const ID_COMMAND_BAR_SEND: WidgetId = WidgetId::named("shell.command_bar.send");
pub(crate) const ID_COMMAND_BAR_ACTION_BASE: WidgetId = WidgetId::named("shell.command_bar.action");
pub(crate) const ID_COMMAND_BAR_CLOSE: WidgetId = WidgetId::named("shell.command_bar.close");

pub(crate) const ANIM_THEME_LERP: AnimKey = AnimKey(0x5448_454D_4501);
pub(crate) const ANIM_PRESS: AnimKey = AnimKey(0x5052_4553_5301);
pub(crate) const ANIM_ARR_OVERSCROLL: AnimKey = AnimKey(0x4F56_4552_5301);
pub(crate) const ANIM_TOAST: AnimKey = AnimKey(0x544F_4153_5401);
pub(crate) const ANIM_DOCK_SCROLL: AnimKey = AnimKey(0x444F_434B_5301);
pub(crate) const ANIM_PEEK_BASE: u64 = 0x5045_454B_0000_0000;

const OVL_FILE_MENU: OverlayId = OverlayId(1_000_001);
const OVL_EXPORT_MENU: OverlayId = OverlayId(1_000_002);
const OVL_WAV_RATE_MENU: OverlayId = OverlayId(1_000_026);
const OVL_ADD_TRACK_MENU: OverlayId = OverlayId(1_000_003);
const OVL_ADD_DEVICE_MENU: OverlayId = OverlayId(1_000_004);
const OVL_COLOR_PICKER: OverlayId = OverlayId(1_000_005);
const OVL_THEME_MENU: OverlayId = OverlayId(1_000_006);
const OVL_ENGINE_MENU: OverlayId = OverlayId(1_000_007);
const OVL_DEVICE_PRESET_MENU: OverlayId = OverlayId(1_000_008);
const OVL_TOAST: OverlayId = OverlayId(1_000_009);
const OVL_ADD_MODULATOR_MENU: OverlayId = OverlayId(1_000_011);
const OVL_MOD_MAP_BANNER: OverlayId = OverlayId(1_000_012);
const OVL_MODAL_DIALOG: OverlayId = OverlayId(1_000_013);
const OVL_COMMAND_BAR: OverlayId = OverlayId(1_000_014);
const OVL_QUANTIZE_MENU: OverlayId = OverlayId(1_000_015);
const OVL_IO_IN_MENU: OverlayId = OverlayId(1_000_016);
const OVL_IO_MIDI_IN_MENU: OverlayId = OverlayId(1_000_017);
const OVL_IO_AUDIO_IN_MENU: OverlayId = OverlayId(1_000_018);
const OVL_IO_OUT_MENU: OverlayId = OverlayId(1_000_019);
const OVL_AUTO_TARGET_MENU: OverlayId = OverlayId(1_000_020);
const OVL_AUTO_MODE_MENU: OverlayId = OverlayId(1_000_021);
const OVL_TOPBAR_AUTO_MODE_MENU: OverlayId = OverlayId(1_000_022);
const OVL_SELBAR_MORE: OverlayId = OverlayId(1_000_024);
const OVL_PIANO_NOTES: OverlayId = OverlayId(piano_roll::ID_PR_SELBAR_MORE.0);

pub(crate) const ENGINE_SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 88_200, 96_000];
pub(crate) const ENGINE_BUFFER_SIZES: [u32; 5] = [64, 128, 256, 512, 1024];

/// Transient toast notice rendered on `ZLayer::Toast`.
#[derive(Clone, Debug, PartialEq)]
pub struct ToastNotice {
    pub message: String,
    pub is_error: bool,
    pub remaining_sec: f32,
}

/// Out-of-process CLAP plugin crash banner slot rendered at the top of the center workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClapCrashBanner {
    pub plugin_name: String,
    pub device_id: u64,
    pub detail: String,
}

/// Non-blurred modal dialog slot (`ZLayer::Modal`) for Preferences, Crash Recovery, and CLAP Scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellDialogSlot {
    Preferences { active_tab: u8 },
    CrashRecovery { journal_summary: String },
    UnsavedChanges { save_as: bool },
    TemporaryInserts,
    DeleteTrackWithInsert { target: String },
    HistoryWithInserts { redo: bool, target: String },
    DisconnectedInsert { target: String },
    LeaveWithDisconnectedInserts,
    PluginScan { status: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryShortcut {
    Preferences,
    CommandBar,
}

/// One track row inside the Docked Clip Launcher column, locked 1:1 to `ArrangerRowLayout`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LauncherRowSlot {
    pub track_id: u64,
    pub row_rect: Rect,
    pub stop_rect: Rect,
}

/// Docked Clip Launcher slot geometry (aligned 1:1 with `arranger` track rows in `ViewMode::Arrange`).
#[derive(Clone, Debug, Default)]
pub struct LauncherSlotLayout {
    pub rect: Rect,
    pub header: Rect,
    pub back_to_arranger_btn: Rect,
    pub rows: Vec<LauncherRowSlot>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(crate) enum DockInteractiveDrag {
    ClipStretchRatio {
        clip_id: u64,
        start_ratio: f32,
    },
    ClipFinePitch {
        clip_id: u64,
        start_cents: i32,
    },
    ClipLoopStart {
        clip_id: u64,
        start_bars: f32,
    },
    ClipLoopLen {
        clip_id: u64,
        start_bars: f32,
    },
    ClipPreviewPlayhead {
        start_tick: f64,
    },
    ModSlotDepth {
        slot_id: u64,
        start_depth: f32,
    },
    ModMapTargetDepth {
        slot_id: u64,
        device_id: u64,
        param_id: u64,
        param_key: String,
        param_label: String,
        start_depth: f32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ActivePopover {
    #[default]
    None,
    FileMenu,
    ExportMenu,
    WavRateMenu,
    AddTrackMenu,
    AddDeviceMenu,
    AddDeviceAtSlot(usize),
    ThemeMenu,
    EngineMenu,
    DevicePresetMenu(u64),
    AddModulatorMenu(u64),
    QuantizeMenu,
    IoInMenu,
    IoMidiInMenu,
    IoAudioInMenu,
    IoOutMenu,
    AutoTargetMenu,
    AutoModeMenu,
    TopBarAutoModeMenu,
    SelectionBarMore,
    PianoNotes {
        clip_id: u64,
        docked: bool,
    },
}

pub(crate) const INPUT_OPTIONS: &[&str] = &[
    "立体声输入 1–2",
    "单声道输入 1",
    "全部 MIDI · 通道 1",
    "全部 MIDI",
    "无输入",
];

pub(crate) const HYBRID_MIDI_OPTIONS: &[&str] =
    &["全部 MIDI · 通道 1", "全部 MIDI", "MIDI 通道 2", "无输入"];

pub(crate) const HYBRID_AUDIO_OPTIONS: &[&str] =
    &["立体声输入 1–2", "立体声输入 3–4", "单声道输入 1", "无输入"];

pub(crate) const AUTO_MODE_OPTIONS: &[(TopBarAutoMode, &str, &str)] = &[
    (
        TopBarAutoMode::Read,
        TopBarAutoMode::Read.label(),
        "仅读取自动化",
    ),
    (
        TopBarAutoMode::Touch,
        TopBarAutoMode::Touch.label(),
        "触碰写入后回弹",
    ),
    (
        TopBarAutoMode::Latch,
        TopBarAutoMode::Latch.label(),
        "锁定写入当前值",
    ),
    (
        TopBarAutoMode::Write,
        TopBarAutoMode::Write.label(),
        "覆盖写入轨迹",
    ),
];

#[derive(Clone, Debug)]
pub(crate) struct PopoverLayout {
    pub overlay_id: OverlayId,
    pub rect: Rect,
    pub anchor: Rect,
    pub items: Vec<(Rect, String, String, bool)>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorPickerLayout {
    pub rect: Rect,
    pub anchor: Rect,
    pub swatches: [Rect; 16],
    pub apply_to_track: Rect,
    pub default_btn: Rect,
}

pub(crate) const FILE_MENU_ITEMS: &[(&str, &str)] = &[
    ("新建工程", "Ctrl+N"),
    ("打开工程...", "Ctrl+O"),
    ("保存", "Ctrl+S"),
    ("另存为...", "Ctrl+Shift+S"),
    ("导入音频...", ""),
    ("导入 MIDI...", ""),
    ("导入 DAWproject...", ""),
    ("撤销", "Ctrl+Z"),
    ("重做", "Ctrl+Shift+Z"),
];

pub(crate) const EXPORT_MENU_ITEMS: &[(&str, &str)] = &[
    ("导出 WAV 音频...", ""),
    ("导出 MIDI (.mid)...", ""),
    ("导出 DAWproject...", ""),
    ("按采样率导出 WAV…", "›"),
];

pub(crate) const WAV_MENU_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];

pub(crate) const ADD_TRACK_MENU_ITEMS: &[(&str, &str)] = &[
    ("MIDI / 乐器轨", ""),
    ("音频轨", ""),
    ("编组轨", ""),
    ("返回轨", ""),
];

pub(crate) const ADD_DEVICE_MENU_ITEMS: &[(&str, &str)] = &[
    ("Basic Synth", "purloom.basic-synth"),
    ("Wavetable Synth", "purloom.wavetable-synth"),
    ("FM Synth", "purloom.fm-synth"),
    ("Drum Kit", "purloom.drum-kit"),
    ("Peak EQ", "purloom.peak-eq"),
    ("Compressor", "purloom.compressor"),
    ("Reverb", "purloom.reverb"),
    ("Feedback Echo", "purloom.feedback-echo"),
    ("Delay", "purloom.delay"),
    ("Chorus", "purloom.chorus"),
    ("LFO", "purloom.lfo"),
    ("Env Follower", "purloom.follower"),
    ("Macro", "purloom.macro"),
    ("Random", "purloom.random"),
    ("FX Layer", "purloom.fx-layer"),
    ("Instrument Layer", "purloom.instrument-layer"),
    ("FX Selector", "purloom.fx-selector"),
    ("Note FX", "purloom.note-fx"),
];

pub(crate) const THEME_MENU_ITEMS: &[(ThemeId, &str, &str)] = &[
    (ThemeId::Day, "Day", "暖纸白"),
    (ThemeId::Night, "Night", "月夜深灰"),
    (ThemeId::Meadow, "Meadow", "草甸亚麻"),
    (ThemeId::Tide, "Tide", "潮汐岩灰"),
];

/// Output of one `V2Workbench::frame` tick.
pub struct V2FrameOutput {
    pub frame: FrameScene,
    pub playhead_color: Color,
    pub theme_epoch: u64,
    pub cursor: CursorIcon,
    pub actions: Vec<V2Action>,
    pub wants_redraw: bool,
}

#[derive(PartialEq)]
pub(crate) struct SelectionBarContext {
    window_width: f32,
    center_width: f32,
    center_x: f32,
    clip: u64,
    selection: Vec<u64>,
    range: Option<(u64, f64, f64)>,
}

/// Complete Purloom Studio v2 GPU workbench state.
pub struct V2Workbench {
    pub workspace: Workspace,
    pub vm: StudioViewModel,
    pub toast: Option<ToastNotice>,
    pub mod_dock: ModulatorDockState,
    pub clip_dock: ClipDockState,
    pub launcher_open: bool,
    pub launcher_width: f32,
    pub(crate) launcher_in_left_slot: bool,
    pub clap_crash_banner: Option<ClapCrashBanner>,
    pub active_dialog: Option<ShellDialogSlot>,
    pub settings_state: crate::dialogs_settings::SettingsModalState,
    pub graph_interaction: crate::modular_graph::ModularGraphInteraction,
    pub(crate) text: TextEngine,
    pub(crate) layout_tree: LayoutTree,
    pub(crate) hits: HitStack,
    pub(crate) input: InputState,
    pub(crate) springs: SpringClock,
    pub(crate) ambient: AmbientClock,
    pub(crate) overlays: OverlayStack,
    pub(crate) clay_budget: ClayBudget,
    pub(crate) grain: Arc<Mask>,
    pub(crate) theme_epoch: u64,
    pub(crate) last_theme: ThemeId,
    pub(crate) theme_from: Option<Palette>,
    pub(crate) last_palette: Palette,
    pub(crate) next_peek_id: u64,
    pub(crate) known_peeks: Vec<u64>,
    pub(crate) drag: Option<ActiveDrag>,
    pub(crate) dock_drag: Option<DockInteractiveDrag>,
    pub(crate) drag_active: bool,
    pub(crate) last_press_pos: Option<Point>,
    pub(crate) popover: ActivePopover,
    pub(crate) selbar_folded_items: Vec<crate::selection_bar::SelectionBarFoldedItem>,
    pub(crate) selbar_more_ctx: Option<SelectionBarContext>,
    pub(crate) context_menu: Option<clicks::popover::ContextMenuState>,
    pub(crate) param_clipboard: Option<f32>,
    track_rename: Option<track_rename::TrackRename>,
    pub(crate) inline_edit: Option<clicks::popover::InlineNumericSession>,
    pub(crate) command_bar_open: bool,
    pub actions_menu_open: bool,
    pub actions_menu_zone: crate::actions_menu::ActionsMenuZone,
    pub arranger_range: Option<(u64, f64, f64)>,
    pub delete_key_removes_track: bool,
    pub(crate) eq_interactive: device_dock::EqCurveInteractiveState,
    pub(crate) frame_mod_ring: Option<(Rect, f32)>,
    pub(crate) frame_drag_ghost: Option<Rect>,
    pub(crate) dock_wheel_latch: f32,
    pub(crate) dock_followed_device: u64,
    pub(crate) dock_followed_width: f32,
    pub(crate) dock_spring_track: u64,
    pub(crate) dock_pan: Option<(f32, f32)>,
    project_scroll: sidebar::ProjectScroll,
    pub(crate) auditioning_browser_key: Option<String>,
    pub(crate) last_frame_layout_passes: usize,
}

impl V2Workbench {
    pub fn new(vm: StudioViewModel) -> Self {
        Self::with_text(vm, TextEngine::new())
    }

    pub fn bundled_for_tests(vm: StudioViewModel) -> Self {
        Self::with_text(vm, TextEngine::bundled_only())
    }

    fn with_text(vm: StudioViewModel, text: TextEngine) -> Self {
        let workspace = Workspace::default();
        let initial_theme = workspace.theme;
        Self {
            workspace,
            vm,
            toast: None,
            mod_dock: ModulatorDockState::default(),
            clip_dock: ClipDockState::default(),
            launcher_open: false,
            launcher_width: 196.0,
            launcher_in_left_slot: false,
            clap_crash_banner: None,
            active_dialog: None,
            settings_state: crate::dialogs_settings::SettingsModalState::default(),
            graph_interaction: crate::modular_graph::ModularGraphInteraction::default(),
            text,
            layout_tree: LayoutTree::with_capacity(16),
            hits: HitStack::new(),
            input: InputState::new(),
            springs: SpringClock::new(),
            ambient: AmbientClock::default(),
            overlays: OverlayStack::new(),
            clay_budget: ClayBudget::new(),
            grain: paper_grain_mask(96, 0x5055_524C),
            theme_epoch: 1,
            last_theme: initial_theme,
            theme_from: None,
            last_palette: *initial_theme.palette(),
            next_peek_id: 1,
            known_peeks: Vec::new(),
            drag: None,
            dock_drag: None,
            drag_active: false,
            last_press_pos: None,
            popover: ActivePopover::None,
            selbar_folded_items: Vec::new(),
            selbar_more_ctx: None,
            context_menu: None,
            param_clipboard: None,
            track_rename: None,
            inline_edit: None,
            command_bar_open: false,
            actions_menu_open: false,
            actions_menu_zone: crate::actions_menu::ActionsMenuZone::Transport,
            arranger_range: None,
            delete_key_removes_track: true,
            eq_interactive: device_dock::EqCurveInteractiveState::default(),
            frame_mod_ring: None,
            frame_drag_ghost: None,
            dock_wheel_latch: 0.0,
            dock_followed_device: 0,
            dock_followed_width: 0.0,
            dock_spring_track: 0,
            dock_pan: None,
            project_scroll: sidebar::ProjectScroll::default(),
            auditioning_browser_key: None,
            last_frame_layout_passes: 0,
        }
    }

    pub fn set_launcher_open(&mut self, open: bool) {
        self.launcher_open = open;
    }

    pub fn toggle_launcher(&mut self) {
        self.launcher_open = !self.launcher_open;
    }

    pub fn show_clap_crash_banner(
        &mut self,
        plugin_name: impl Into<String>,
        device_id: u64,
        detail: impl Into<String>,
    ) {
        self.clap_crash_banner = Some(ClapCrashBanner {
            plugin_name: plugin_name.into(),
            device_id,
            detail: detail.into(),
        });
    }

    pub fn clear_clap_crash_banner(&mut self) {
        self.clap_crash_banner = None;
    }

    /// Row numbers can be reused after filtering. Keep the playing entry's stable key instead.
    pub fn confirm_browser_audition(&mut self, item_id: u64) {
        self.auditioning_browser_key = self
            .vm
            .browser_items
            .iter()
            .find(|item| item.id == item_id)
            .map(|item| sidebar::cue_key(item).into_owned());
    }

    pub fn clear_browser_audition(&mut self) {
        self.auditioning_browser_key = None;
    }

    /// A menu from the previous project must never edit a reused device ID.
    pub fn clear_project_transients(&mut self) {
        self.project_scroll = sidebar::ProjectScroll::default();
        self.auditioning_browser_key = None;
        self.context_menu = None;
        self.track_rename = None;
        self.inline_edit = None;
        self.arranger_range = None;
        self.input = InputState::new();
        self.hits = HitStack::new();
        self.drag = None;
        self.dock_drag = None;
        self.drag_active = false;
        self.last_press_pos = None;
        self.popover = ActivePopover::None;
        self.selbar_more_ctx = None;
        self.graph_interaction = Default::default();
        self.eq_interactive = Default::default();
        self.mod_dock = Default::default();
        self.clip_dock = Default::default();
        self.dock_pan = None;
        self.dock_wheel_latch = 0.0;
        self.dock_spring_track = 0;
        self.reveal_selected_device();
    }

    pub fn open_command_bar(&mut self) {
        self.popover = ActivePopover::None;
        self.actions_menu_open = false;
        self.context_menu = None;
        self.vm.color_picker_open = false;
        self.command_bar_open = true;
        let mut dummy = Vec::new();
        self.input.set_focus(Some(ID_COMMAND_BAR_INPUT), &mut dummy);
    }

    pub fn toggle_actions_menu(&mut self) {
        self.toggle_actions_menu_zone(crate::actions_menu::ActionsMenuZone::Transport);
    }

    pub fn toggle_actions_menu_zone(&mut self, zone: crate::actions_menu::ActionsMenuZone) {
        self.popover = ActivePopover::None;
        self.close_command_bar();
        self.context_menu = None;
        self.vm.color_picker_open = false;
        if self.actions_menu_open && self.actions_menu_zone == zone {
            self.actions_menu_open = false;
        } else {
            self.actions_menu_zone = zone;
            self.actions_menu_open = true;
        }
    }

    pub fn close_command_bar(&mut self) {
        self.command_bar_open = false;
        if matches!(
            self.input.focus(),
            Some(ID_COMMAND_BAR_INPUT | ID_COMMAND_BAR_SEND)
        ) {
            let mut dummy = Vec::new();
            self.input.set_focus(None, &mut dummy);
        }
    }

    pub fn open_preferences(&mut self, active_tab: u8) {
        use crate::dialogs_settings::SettingsTab;
        self.popover = ActivePopover::None;
        let tab = match active_tab {
            0 => SettingsTab::General,
            1 => SettingsTab::Audio,
            2 => SettingsTab::Shortcuts,
            3 => SettingsTab::Theme,
            _ => SettingsTab::Extensions,
        };
        self.settings_state.open_tab(tab);
        self.active_dialog = Some(ShellDialogSlot::Preferences { active_tab });
    }

    pub fn open_preferences_tab(&mut self, tab: crate::dialogs_settings::SettingsTab) {
        let idx = crate::dialogs_settings::SettingsTab::ALL
            .iter()
            .position(|&t| t == tab)
            .unwrap_or(0) as u8;
        self.open_preferences(idx);
    }

    pub fn open_unsaved_changes(&mut self, save_as: bool) {
        self.open_project_prompt(ShellDialogSlot::UnsavedChanges { save_as });
    }

    pub fn open_temporary_inserts(&mut self) {
        self.open_project_prompt(ShellDialogSlot::TemporaryInserts);
    }

    pub fn open_track_insert_deletion(&mut self, target: String) {
        self.open_project_prompt(ShellDialogSlot::DeleteTrackWithInsert { target });
    }

    pub fn open_insert_history(&mut self, redo: bool, target: String) {
        self.open_project_prompt(ShellDialogSlot::HistoryWithInserts { redo, target });
    }

    pub fn open_disconnected_insert(&mut self, target: String) {
        self.open_project_prompt(ShellDialogSlot::DisconnectedInsert { target });
    }

    pub fn open_disconnected_exit(&mut self) {
        self.open_project_prompt(ShellDialogSlot::LeaveWithDisconnectedInserts);
    }

    pub fn temporary_insert_prompt_visible(&self) -> bool {
        self.active_dialog
            .as_ref()
            .is_some_and(ShellDialogSlot::is_insert_prompt)
            && self.hits.get(LEAVE_TEMPORARY_INSERTS).is_some()
    }

    fn open_project_prompt(&mut self, prompt: ShellDialogSlot) {
        self.hits = HitStack::new();
        self.close_dialog();
        self.close_command_bar();
        self.actions_menu_open = false;
        self.context_menu = None;
        self.vm.color_picker_open = false;
        self.track_rename = None;
        self.inline_edit = None;
        self.popover = ActivePopover::None;
        self.input = InputState::new();
        self.drag = None;
        self.dock_drag = None;
        self.dock_pan = None;
        self.drag_active = false;
        self.active_dialog = Some(prompt);
    }

    pub fn open_crash_recovery(&mut self, journal_summary: impl Into<String>) {
        let summary = journal_summary.into();
        if self.vm.crash_recovery.project_title.is_empty() {
            self.vm.crash_recovery.project_title = self.vm.project_title.clone();
        }
        if self.vm.crash_recovery.checkpoint_file.is_empty() {
            self.vm.crash_recovery.checkpoint_file = summary.clone();
        }
        self.open_project_prompt(ShellDialogSlot::CrashRecovery {
            journal_summary: summary,
        });
        self.vm.crash_recovery.open = true;
    }

    pub fn open_plugin_scan(&mut self, status: impl Into<String>) {
        self.popover = ActivePopover::None;
        let s = status.into();
        self.vm.settings.clap_scan_summary = Some(s.clone());
        self.settings_state
            .open_tab(crate::dialogs_settings::SettingsTab::Extensions);
        self.active_dialog = Some(ShellDialogSlot::PluginScan { status: s });
    }

    pub fn close_dialog(&mut self) {
        self.active_dialog = None;
        self.settings_state.close();
        self.vm.crash_recovery.open = false;
    }

    fn handle_modal_key(
        &mut self,
        key: Key,
        mods: purloom_ui_core::Modifiers,
        actions: &mut Vec<V2Action>,
    ) {
        if matches!(
            self.active_dialog,
            Some(ShellDialogSlot::Preferences { .. })
        ) && self.settings_state.open
        {
            let (handled, captured) = crate::dialogs_settings::handle_settings_key(
                &mut self.settings_state,
                self.input.focus(),
                key,
                mods,
            );
            if let Some((action_id, cap_key, cap_mods)) = captured {
                actions.push(V2Action::RebindShortcut {
                    action_id,
                    key: cap_key,
                    mods: cap_mods,
                });
            }
            if handled {
                if !self.settings_state.open {
                    self.active_dialog = None;
                }
                return;
            }
        }
        match key {
            Key::Escape => self.close_dialog(),
            Key::Tab => {
                self.input.handle(InputEvent::Key { key, mods }, &self.hits);
            }
            _ => {}
        }
    }

    pub fn show_notice(&mut self, message: impl Into<String>, is_error: bool) {
        let msg = message.into();
        if msg.is_empty() {
            return;
        }
        self.toast = Some(ToastNotice {
            message: msg,
            is_error,
            remaining_sec: if is_error { 5.0 } else { 3.0 },
        });
        if self.workspace.reduced_motion {
            self.springs.set(ANIM_TOAST, 1.0);
        } else {
            self.springs.set(ANIM_TOAST, 0.0);
            self.springs.animate_to(ANIM_TOAST, 1.0, springs::panel());
        }
    }

    pub fn clear_notice(&mut self) {
        self.toast = None;
        self.springs.remove(ANIM_TOAST);
    }

    pub fn active_toast(&self) -> Option<&ToastNotice> {
        self.toast.as_ref()
    }

    pub fn text_input_active(&self) -> bool {
        self.editing_track_name() || Self::is_text_field(self.input.focus())
    }

    pub(crate) fn is_text_field(id: Option<WidgetId>) -> bool {
        matches!(
            id,
            Some(ID_COMMAND_BAR_INPUT | sidebar::ID_ASSISTANT_INPUT | sidebar::ID_SEARCH)
        )
    }

    pub fn focused_widget(&self) -> Option<WidgetId> {
        self.input.focus()
    }

    pub fn reveal_selected_device(&mut self) {
        self.dock_followed_device = 0;
    }

    pub fn hit_stack(&self) -> &HitStack {
        &self.hits
    }

    pub fn set_theme(&mut self, theme: ThemeId) {
        if self.workspace.update(WorkspaceMsg::SetTheme(theme)) {
            self.last_theme = theme;
            self.theme_epoch = self.theme_epoch.wrapping_add(1);
            self.theme_from = None;
            self.last_palette = *theme.palette();
            self.springs.set(ANIM_THEME_LERP, 1.0);
        }
        self.sync_settings_vm_from_workspace();
    }

    pub fn set_custom_palette(&mut self, custom: Option<(String, Palette)>) {
        self.workspace
            .update(WorkspaceMsg::SetCustomPalette(custom));
        self.last_theme = self.workspace.theme;
        self.theme_epoch = self.theme_epoch.wrapping_add(1);
        self.theme_from = None;
        self.last_palette = self.workspace.active_palette();
        self.springs.set(ANIM_THEME_LERP, 1.0);
        self.sync_settings_vm_from_workspace();
    }

    pub fn set_theme_pack(&mut self, pack: Option<purloom_ui_core::LoadedThemePack>) {
        self.workspace
            .update(WorkspaceMsg::SetThemePack(pack.map(Box::new)));
        self.last_theme = self.workspace.theme;
        self.theme_epoch = self.theme_epoch.wrapping_add(1);
        self.theme_from = None;
        self.last_palette = self.workspace.active_palette();
        self.springs.set(ANIM_THEME_LERP, 1.0);
        self.sync_settings_vm_from_workspace();
    }

    pub fn sync_settings_vm_from_workspace(&mut self) {
        self.vm.settings.active_theme = self.workspace.theme;
        self.vm.settings.control_craft = self.workspace.craft_override;
        self.vm.settings.custom_theme_id = self
            .workspace
            .custom_theme_pack
            .as_ref()
            .map(|p| p.id.clone());
        self.vm.settings.custom_theme_name = self.workspace.custom_theme_name.clone();
        self.vm.settings.ambient_mode = self.workspace.ambient_mode;
        self.vm.settings.reduced_motion = self.workspace.reduced_motion;
        self.vm.settings.reduce_transparency = self.workspace.reduce_transparency;
    }

    pub fn apply_backdrop_preset(&mut self, preset: crate::dialogs_settings::BackdropPresetKind) {
        use crate::dialogs_settings::BackdropPresetKind;
        use purloom_ui_core::{
            BackdropShaderKind, BackdropShaderParams, BackdropSpec, CuratedThemeKind,
            LoadedThemePack, PaletteOverrides, ThemePack,
        };

        if preset == BackdropPresetKind::Auto {
            if let Some(mut pack) = self.workspace.custom_theme_pack.clone() {
                if pack.id == "custom_backdrop" || pack.id == "custom_backdrop_image" {
                    let t = self.workspace.theme;
                    self.set_theme(t);
                    self.sync_settings_vm_from_workspace();
                    return;
                }
                if let Some(curated) = CuratedThemeKind::from_id(&pack.id) {
                    pack.backdrop = curated.load().pack.backdrop;
                } else {
                    pack.backdrop = None;
                }
                let pal = pack.resolved_palette();
                let craft = pack.to_theme_craft(&pal);
                self.set_theme_pack(Some(LoadedThemePack {
                    pack,
                    palette: pal,
                    craft,
                    backdrop_image: None,
                }));
            } else {
                let t = self.workspace.theme;
                self.set_theme(t);
                self.sync_settings_vm_from_workspace();
            }
            return;
        }

        let backdrop = match preset {
            BackdropPresetKind::Auto => unreachable!(),
            BackdropPresetKind::TideOcean => BackdropSpec::Shader {
                shader: BackdropShaderKind::TideOcean,
                params: BackdropShaderParams::default(),
            },
            BackdropPresetKind::GradientWave => BackdropSpec::Shader {
                shader: BackdropShaderKind::GradientWave,
                params: BackdropShaderParams::default(),
            },
            BackdropPresetKind::Solid => BackdropSpec::Solid,
        };

        let mut pack = if let Some(mut existing) = self.workspace.custom_theme_pack.clone() {
            if existing.id == "custom_backdrop" || existing.id == "custom_backdrop_image" {
                existing.id = "custom_backdrop".to_owned();
                existing.name = format!("{} · {}", self.workspace.theme.name(), preset.label());
            }
            existing
        } else {
            let active_pal = self.workspace.active_palette();
            let active_craft = self.workspace.active_craft();
            ThemePack {
                schema_version: purloom_ui_core::THEME_PACK_SCHEMA_VERSION,
                id: "custom_backdrop".to_owned(),
                name: format!(
                    "{} · {}",
                    self.workspace.active_theme_name(),
                    preset.label()
                ),
                base_preset: Some(self.workspace.theme),
                palette: if self.workspace.custom_palette.is_some() {
                    PaletteOverrides::from_palette(&active_pal)
                } else {
                    PaletteOverrides::default()
                },
                control_craft: self.workspace.craft_override,
                craft_params: Some(active_craft.craft_params),
                backdrop: None,
                clip_material: Some(active_craft.clip_material),
                sheet_material: Some(active_craft.sheet_material),
            }
        };
        pack.backdrop = Some(backdrop);
        let pal = pack.resolved_palette();
        let craft = pack.to_theme_craft(&pal);
        self.set_theme_pack(Some(LoadedThemePack {
            pack,
            palette: pal,
            craft,
            backdrop_image: None,
        }));
    }

    pub(crate) fn switch_theme_animated(&mut self, theme: ThemeId) {
        if self.workspace.update(WorkspaceMsg::SetTheme(theme)) {
            self.begin_theme_transition(theme);
        }
    }

    pub(crate) fn begin_theme_transition(&mut self, theme: ThemeId) {
        self.last_theme = theme;
        self.theme_epoch = self.theme_epoch.wrapping_add(1);
        if self.workspace.reduced_motion {
            self.theme_from = None;
            self.last_palette = self.workspace.active_palette();
            self.springs.set(ANIM_THEME_LERP, 1.0);
        } else {
            self.theme_from = Some(self.last_palette);
            self.springs.set(ANIM_THEME_LERP, 0.0);
            self.springs.animate_to(
                ANIM_THEME_LERP,
                1.0,
                SpringSpec::new(0.24, 1.0).with_rest_epsilons(0.002, 0.01),
            );
        }
    }

    pub(crate) fn open_peek_with_anchor(&mut self, target: PeekTarget, anchor: Rect) -> u64 {
        let pid = self.next_peek_id;
        self.next_peek_id += 1;
        let anchor_arr = [anchor.x, anchor.y, anchor.width, anchor.height];
        self.workspace.update(WorkspaceMsg::OpenPeek(PeekState::new(
            pid, target, anchor_arr,
        )));
        self.known_peeks.push(pid);
        let key = AnimKey(ANIM_PEEK_BASE ^ pid);
        if self.workspace.reduced_motion {
            self.springs.set(key, 1.0);
        } else {
            self.springs.set(key, 0.0);
            self.springs.animate_to(key, 1.0, springs::peek());
        }
        pid
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.popover = ActivePopover::None;
        self.vm.view_mode = mode;
        self.workspace
            .update(WorkspaceMsg::SetPreset(mode.to_preset()));
        if matches!(mode, ViewMode::Comp | ViewMode::Edit) {
            self.workspace.bottom_open = false;
        }
        if self.vm.selected_track().is_none() {
            self.vm.selected_track_id = self
                .vm
                .tracks
                .iter()
                .find(|t| t.kind != TrackKindVm::Master)
                .or_else(|| self.vm.tracks.first())
                .map_or(0, |t| t.id);
        }
        if mode == ViewMode::Comp {
            self.vm.select_comp_clip();
            self.vm.refresh_multi_select_summary();
        } else if mode == ViewMode::Edit {
            let has_midi_sel = self
                .vm
                .selected_clip()
                .is_some_and(|c| c.kind == ClipKindVm::Midi);
            if !has_midi_sel {
                if let Some(mc) = self
                    .vm
                    .clips
                    .iter()
                    .find(|c| c.kind == ClipKindVm::Midi && c.track_id == self.vm.selected_track_id)
                    .or_else(|| self.vm.clips.iter().find(|c| c.kind == ClipKindVm::Midi))
                {
                    self.vm.selected_clip_id = mc.id;
                    self.vm.selected_track_id = mc.track_id;
                }
            }
        }
    }

    /// Opens a contextual floating Peek card anchored to the currently selected clip, device, or crossfade.
    pub fn open_context_peek(&mut self) {
        let target = match self.vm.view_mode {
            ViewMode::Arrange => PeekTarget::Clip(self.vm.selected_clip_id),
            ViewMode::Mix => PeekTarget::Device(self.vm.selected_device_id),
            ViewMode::Comp => PeekTarget::Crossfade(1),
            ViewMode::Edit => return,
        };
        self.open_peek_with_anchor(target, Rect::ZERO);
    }

    fn panel_geom_signature(&self) -> (bool, u32, bool, u32, bool, u32, bool, u32, bool, bool) {
        (
            self.workspace.left_open,
            self.workspace.left_width.to_bits(),
            self.workspace.bottom_open,
            self.workspace.bottom_height.to_bits(),
            self.workspace.right_open,
            self.workspace.right_width.to_bits(),
            self.launcher_open && self.vm.view_mode == ViewMode::Arrange,
            self.launcher_width.to_bits(),
            self.clap_crash_banner.is_some(),
            is_bottom_dock_collapsed(&self.workspace, &self.vm),
        )
    }

    fn sync_peek_springs(&mut self) {
        let reduced = self.workspace.reduced_motion;
        for p in &self.workspace.peeks {
            if !self.known_peeks.contains(&p.id) {
                self.known_peeks.push(p.id);
                let key = AnimKey(ANIM_PEEK_BASE ^ p.id);
                if reduced {
                    self.springs.set(key, 1.0);
                } else {
                    self.springs.set(key, 0.0);
                    self.springs.animate_to(key, 1.0, springs::peek());
                }
            }
        }
        self.known_peeks.retain(|&pid| {
            let alive = self.workspace.peeks.iter().any(|p| p.id == pid);
            if !alive {
                self.springs.remove(AnimKey(ANIM_PEEK_BASE ^ pid));
            }
            alive
        });
    }

    /// Composes one frame from logical dimensions `(width, height)` at DPI `scale`.
    pub fn frame(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
    ) -> V2FrameOutput {
        let s = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let phys_w = (width.max(1) as f32 * s).round().max(1.0) as u32;
        let phys_h = (height.max(1) as f32 * s).round().max(1.0) as u32;
        self.frame_physical(phys_w, phys_h, s, dt, events)
    }

    /// Composes one frame sized to exact physical surface pixels `(phys_width, phys_height)` at
    /// DPI `scale` so live swapchains (`wgpu::Surface`) never mismatch Win32 HWND extents on HiDPI.
    pub fn frame_physical(
        &mut self,
        phys_width: u32,
        phys_height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
    ) -> V2FrameOutput {
        self.frame_physical_with_shortcuts(phys_width, phys_height, scale, dt, events, None)
    }

    pub fn frame_physical_with_shortcuts(
        &mut self,
        phys_width: u32,
        phys_height: u32,
        scale: f32,
        dt: f32,
        events: &[InputEvent],
        entry_shortcut: Option<&dyn Fn(Key, Modifiers) -> Option<EntryShortcut>>,
    ) -> V2FrameOutput {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let elapsed = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.dock_wheel_latch = (self.dock_wheel_latch - elapsed).max(0.0);
        let safe_dt = elapsed.min(0.1);
        let phys_w = phys_width.max(1);
        let phys_h = phys_height.max(1);
        let w = (phys_w as f32 / scale).max(320.0);
        let h = (phys_h as f32 / scale).max(240.0);
        let win = Rect::new(0.0, 0.0, w, h);
        self.text.set_scale(scale);

        self.last_frame_layout_passes = 0;
        self.frame_mod_ring = None;
        self.frame_drag_ghost = None;
        self.vm.resolve_note_selection();
        self.mod_dock.sync_from_vm(&self.vm);
        self.clip_dock.sync_from_vm(&self.vm);

        if self.workspace.theme != self.last_theme {
            self.begin_theme_transition(self.workspace.theme);
        }
        self.sync_peek_springs();

        let geom_before = self.panel_geom_signature();
        let show_launcher = self.launcher_open && self.vm.view_mode == ViewMode::Arrange;
        let has_clap_banner = self.clap_crash_banner.is_some();
        let bottom_collapsed = is_bottom_dock_collapsed(&self.workspace, &self.vm);
        let mut regions = compute_shell_regions_for(
            &mut self.layout_tree,
            win,
            &self.workspace,
            show_launcher,
            self.launcher_width,
            has_clap_banner,
            bottom_collapsed,
        );
        self.last_frame_layout_passes += 1;

        let top_pin_cnt = topbar::topbar_pinned_actions(&self.workspace).len();
        let mut top_l = topbar::layout_topbar_with_pins(regions.topbar, top_pin_cnt);
        let mut foot_l = footer::layout_footer(regions.footer, self.vm.view_mode == ViewMode::Comp);
        let mut insp_l = regions
            .left
            .map(|r| inspector::layout_inspector_for(r, &self.vm, &self.workspace));
        let mut side_l = regions
            .right
            .map(|r| sidebar::layout_sidebar_with_scroll(r, &self.vm, &mut self.project_scroll));
        let mut dock_l = regions.bottom.map(|r| {
            device_dock::layout_dock_with_state(r, &self.vm, &self.workspace, &self.mod_dock)
        });
        if let Some(dock) = &dock_l {
            self.follow_dock_selection(dock);
        }
        let mut arr_l = matches!(self.vm.view_mode, ViewMode::Arrange | ViewMode::Mix)
            .then(|| arranger::layout_arranger(regions.center, &self.vm));
        let mut sel_bar_l = arr_l.as_ref().and_then(|al| {
            if self.active_dialog.is_none() && self.vm.view_mode == ViewMode::Arrange {
                crate::selection_bar::layout_selection_bar_measured(
                    al,
                    &self.vm,
                    self.arranger_range,
                    Some(&self.workspace.pinned_actions),
                    &mut self.text,
                )
            } else {
                None
            }
        });
        self.sync_selection_bar_more_state(&regions, &sel_bar_l);
        let mut pr_l = (self.vm.view_mode == ViewMode::Edit)
            .then(|| piano_roll::layout_piano_roll(regions.center, &self.vm));
        let mut comp_l = (self.vm.view_mode == ViewMode::Comp)
            .then(|| comping::layout_comping(regions.center, &self.vm));
        if self.vm.launcher.track_states.is_empty() && !self.vm.tracks.is_empty() {
            self.vm.launcher = crate::launcher::LauncherPanelVm::from_tracks(&self.vm);
        }
        let mut launcher_l = regions
            .launcher
            .map(|lr| crate::launcher::layout_launcher(lr, &self.vm, &self.vm.launcher));
        let mut mod_banner_rect = layout_mod_map_banner(regions.center, &self.mod_dock);
        if self.active_dialog.is_some() {
            self.sync_settings_vm_from_workspace();
        }
        self.settings_state
            .retain_insert_release(match self.active_dialog {
                Some(ShellDialogSlot::Preferences { .. }) => {
                    self.vm.settings.selected_insert.as_ref()
                }
                _ => None,
            });
        let mut dialog_l = self
            .active_dialog
            .as_ref()
            .map(|d| layout_active_dialog(win, d, &self.settings_state, &self.vm));
        let mut peek_ls: Vec<PeekLayout> = self
            .workspace
            .peeks
            .iter()
            .map(|p| {
                let st = self
                    .springs
                    .get(AnimKey(ANIM_PEEK_BASE ^ p.id))
                    .unwrap_or(1.0);
                let bounds = peek_safe_bounds(&regions, p.target, &self.workspace);
                peek::layout_peek_scaled(p, bounds, &self.vm, st)
            })
            .collect();
        let mut pop_l = layout_active_popover(
            self.popover,
            win,
            &top_l,
            &foot_l,
            &arr_l,
            &sel_bar_l,
            &insp_l,
            &dock_l,
            &self.vm,
            &self.workspace,
        );
        let mut actions_menu_l = self.actions_menu_open.then(|| {
            let anchor = if self.actions_menu_zone == crate::actions_menu::ActionsMenuZone::Arrange
            {
                sel_bar_l
                    .as_ref()
                    .and_then(|sb| {
                        sb.buttons
                            .iter()
                            .find(|b| b.id == crate::selection_bar::ID_SELBAR_CUSTOMIZE)
                            .map(|b| b.rect)
                    })
                    .unwrap_or_else(|| {
                        if !top_l.actions_btn.is_empty() {
                            top_l.actions_btn
                        } else {
                            top_l.settings
                        }
                    })
            } else if !top_l.actions_btn.is_empty() {
                top_l.actions_btn
            } else {
                top_l.settings
            };
            crate::actions_menu::layout_actions_menu_for_zone(anchor, win, self.actions_menu_zone)
        });
        let mut color_l = self
            .vm
            .color_picker_open
            .then(|| {
                insp_l
                    .as_ref()
                    .map(|il| layout_color_picker(il.swatch_rect, win))
            })
            .flatten();
        let mut ctx_l = self
            .context_menu
            .as_ref()
            .map(|cm| clicks::popover::layout_context_menu(cm, win));
        let mut toast_rect = self.toast.as_ref().map(|t| {
            layout_toast_rect(
                win,
                regions.footer,
                foot_l.hint_rect,
                dock_l.as_ref(),
                &t.message,
                &mut self.text,
                1.0,
            )
        });
        let mut command_bar_l = self
            .command_bar_open
            .then(|| layout_command_bar(win, &self.vm, &mut self.text));

        self.sync_overlays(
            &peek_ls,
            &pop_l,
            &actions_menu_l,
            &ctx_l,
            &color_l,
            toast_rect,
            mod_banner_rect,
            command_bar_l.as_ref().map(|c| c.rect),
            dialog_l.as_ref().map(ActiveDialogLayout::rect),
        );
        let prompt_was_visible = self.hits.get(UNSAVED_CANCEL).is_some();
        let recovery_was_visible = self
            .hits
            .get(crate::dialogs_settings::ID_RECOVERY_DISCARD)
            .is_some();
        self.sync_piano_menu(&mut pr_l, &mut dock_l);
        self.rebuild_hits(&ShellFrameLayouts {
            regions: &regions,
            top_l: &top_l,
            foot_l: &foot_l,
            insp_l: &insp_l,
            arr_l: &arr_l,
            sel_bar_l: &sel_bar_l,
            pr_l: &pr_l,
            comp_l: &comp_l,
            dock_l: &dock_l,
            side_l: &side_l,
            launcher_l: &launcher_l,
            peek_ls: &peek_ls,
            pop_l: &pop_l,
            actions_menu_l: &actions_menu_l,
            ctx_l: &ctx_l,
            color_l: &color_l,
            toast_rect,
            mod_banner_rect,
            command_bar_l: &command_bar_l,
            dialog_l: &dialog_l,
        });

        let mut actions = Vec::new();
        let mut ui_events = Vec::new();
        let mut pending_file_menu = false;
        let mut command_bar_dismissed = false;
        let mut open_preferences = false;
        let mut post_shortcut_mods = None;
        if dialog_l.is_some() || self.vm.view_mode != ViewMode::Arrange {
            self.track_rename = None;
        }
        let mut inputs = events.iter().copied();
        while let Some(ev) = inputs.next() {
            if self.handle_track_rename(ev, arr_l.as_ref(), &mut actions) {
                continue;
            }
            if matches!(dialog_l, Some(ActiveDialogLayout::CrashRecovery(_))) {
                if matches!(
                    ev,
                    InputEvent::Key {
                        key: Key::Escape,
                        ..
                    }
                ) {
                    self.close_dialog();
                    break;
                }
                if !recovery_was_visible {
                    continue;
                }
                let action = self
                    .input
                    .handle(ev, &self.hits)
                    .into_iter()
                    .find_map(|event| {
                        if let UiEvent::Click {
                            id,
                            button: purloom_ui_core::PointerButton::Primary,
                            ..
                        } = event
                        {
                            crate::dialogs_settings::handle_crash_recovery_click(id)
                        } else {
                            None
                        }
                    });
                if let Some(action) = action {
                    self.apply_settings_ui_action(action, &mut actions);
                    break;
                }
                continue;
            }
            if let Some(ActiveDialogLayout::Unsaved {
                save_as,
                temporary_inserts,
                ..
            }) = &dialog_l
            {
                if !prompt_was_visible {
                    break;
                }
                if matches!(ev,InputEvent::PointerDown {button,..}|InputEvent::PointerUp {button,..} if button != purloom_ui_core::PointerButton::Primary)
                {
                    continue;
                }
                let choice = self
                    .input
                    .handle(ev, &self.hits)
                    .into_iter()
                    .find_map(|event| match event {
                        UiEvent::Escape => Some(UNSAVED_CANCEL),
                        UiEvent::Key {
                            key: Key::Enter,
                            focus,
                            ..
                        } => Some(focus.unwrap_or(if *temporary_inserts {
                            UNSAVED_CANCEL
                        } else {
                            UNSAVED_SAVE
                        })),
                        UiEvent::Key {
                            key: Key::Space,
                            focus,
                            ..
                        } => focus,
                        UiEvent::Click {
                            id,
                            button: purloom_ui_core::PointerButton::Primary,
                            ..
                        } => Some(id),
                        _ => None,
                    });
                match choice {
                    Some(UNSAVED_CANCEL) => {
                        actions.push(V2Action::AnswerUnsaved(UnsavedChoice::Cancel))
                    }
                    Some(LEAVE_TEMPORARY_INSERTS) if *temporary_inserts => {
                        actions.push(V2Action::AnswerUnsaved(UnsavedChoice::Discard))
                    }
                    _ if *temporary_inserts => continue,
                    Some(UNSAVED_DISCARD) => {
                        actions.push(V2Action::AnswerUnsaved(UnsavedChoice::Discard))
                    }
                    Some(UNSAVED_SAVE) if *save_as => {
                        actions.push(V2Action::SaveAs { folder: None })
                    }
                    Some(UNSAVED_SAVE) => {
                        actions.push(V2Action::AnswerUnsaved(UnsavedChoice::Save))
                    }
                    _ => continue,
                }
                break;
            }
            let press = matches!(ev, InputEvent::PointerDown { .. });
            // Clicks dispatch below. A menu opened in this input batch has no painted hit regions yet.
            if press && std::mem::take(&mut pending_file_menu) {
                ui_events.push(UiEvent::Escape);
                continue;
            }
            if !(press && self.overlays.is_open(OVL_FILE_MENU))
                && self.pan_dock_with_middle_button(ev, &dock_l)
            {
                continue;
            }
            if self.inline_edit.is_some() && matches!(ev, InputEvent::Wheel { .. }) {
                continue;
            }
            if let InputEvent::Key { key, mods } = ev {
                if dialog_l.is_some() {
                    self.handle_modal_key(key, mods, &mut actions);
                    continue;
                }
                if command_bar_dismissed {
                    continue;
                }
                if self.input.captured().is_some()
                    && self.inline_edit.is_none()
                    && !self.text_input_active()
                {
                    if key == Key::Delete {
                        continue;
                    }
                    if Self::project_shortcut(key, mods).is_some() {
                        ui_events.extend(self.input.handle(InputEvent::PointerCancel, &self.hits));
                    }
                }
                let entry = match entry_shortcut {
                    Some(resolve) => resolve(key, mods),
                    None => ((mods.ctrl || mods.meta)
                        && matches!(key, Key::Char('k' | 'K' | '\u{0b}')))
                    .then_some(EntryShortcut::CommandBar),
                };
                if entry == Some(EntryShortcut::Preferences)
                    && !self.command_bar_open
                    && self.inline_edit.is_none()
                    && !self.text_input_active()
                    && self.input.captured().is_none()
                {
                    open_preferences = true;
                    post_shortcut_mods = Some(mods);
                    for event in inputs {
                        match event {
                            InputEvent::ModifiersChanged(mods) => post_shortcut_mods = Some(mods),
                            InputEvent::Key {
                                key: Key::Escape,
                                mods,
                            } => {
                                post_shortcut_mods = Some(mods);
                                open_preferences = false;
                            }
                            _ => {}
                        }
                    }
                    break;
                }
                if key == Key::Tab {
                    if let Some(edit) = self.inline_edit.take() {
                        self.restore_layer_focus(&edit);
                    }
                }
                if self.handle_layer_effect_key(key, mods, &mut actions) {
                    continue;
                }
                let command_bar_hotkey = match entry {
                    Some(entry) => entry == EntryShortcut::CommandBar,
                    None => key == Key::F1 && !mods.ctrl && !mods.alt && !mods.meta,
                };
                if self.handle_command_bar_key(key, mods, command_bar_hotkey, &mut actions) {
                    command_bar_dismissed = !self.command_bar_open;
                    continue;
                }
                if self.is_selection_bar_more_open()
                    && matches!(key, Key::Enter | Key::Space)
                    && mods == Default::default()
                {
                    continue;
                }
                if key == Key::Escape {
                    if self.actions_menu_open {
                        self.actions_menu_open = false;
                    } else if self.inline_edit.is_some()
                        || self.context_menu.is_some()
                        || self.popover != ActivePopover::None
                        || self.vm.color_picker_open
                        || self.command_bar_open
                        || self.text_input_active()
                    {
                        // Let UiEvent::Escape close the active overlay/popover first
                        // without clearing arranger_range (V-01 T19).
                    } else if self.arranger_range.is_some() && self.input.captured().is_none() {
                        self.arranger_range = None;
                    } else if self.mod_dock.mapping_slot.is_some() {
                        self.mod_dock.mapping_slot = None;
                    }
                } else if key == Key::Enter
                    && mods.shift
                    && !self.text_input_active()
                    && self.active_dialog.is_none()
                    && self.inline_edit.is_none()
                {
                    // D13: Shift+Enter toggles full-screen Edit view for the selected clip.
                    let next = if self.vm.view_mode == ViewMode::Edit {
                        ViewMode::Arrange
                    } else {
                        ViewMode::Edit
                    };
                    self.cancel_graph_interaction(&mut actions);
                    self.set_view_mode(next);
                    actions.push(V2Action::SetViewMode(next));
                    continue;
                }
            }
            if let InputEvent::PointerDown { pos, .. } = ev {
                if self
                    .inline_edit
                    .as_ref()
                    .is_some_and(|edit| !edit.rect.contains(pos))
                {
                    self.inline_edit = None;
                }
                let dismissed = self.overlays.click_outside(pos);
                let dismiss_only =
                    dismissed.contains(&OVL_FILE_MENU) || dismissed.contains(&OVL_PIANO_NOTES);
                for closed in dismissed {
                    if matches!(
                        closed,
                        OVL_FILE_MENU
                            | OVL_EXPORT_MENU
                            | OVL_WAV_RATE_MENU
                            | OVL_ADD_TRACK_MENU
                            | OVL_ADD_DEVICE_MENU
                            | OVL_THEME_MENU
                            | OVL_ENGINE_MENU
                            | OVL_DEVICE_PRESET_MENU
                            | OVL_ADD_MODULATOR_MENU
                            | OVL_QUANTIZE_MENU
                            | OVL_IO_IN_MENU
                            | OVL_IO_MIDI_IN_MENU
                            | OVL_IO_AUDIO_IN_MENU
                            | OVL_IO_OUT_MENU
                            | OVL_AUTO_TARGET_MENU
                            | OVL_AUTO_MODE_MENU
                            | OVL_TOPBAR_AUTO_MODE_MENU
                            | OVL_SELBAR_MORE
                            | OVL_PIANO_NOTES
                    ) {
                        self.popover = ActivePopover::None;
                        self.selbar_more_ctx = None;
                    } else if closed == crate::actions_menu::OVL_ACTIONS_MENU {
                        self.actions_menu_open = false;
                    } else if closed == OVL_COMMAND_BAR {
                        self.close_command_bar();
                    } else if closed == clicks::popover::OVL_CONTEXT_MENU {
                        self.context_menu = None;
                    } else if closed == OVL_COLOR_PICKER {
                        self.vm.color_picker_open = false;
                    } else if !matches!(closed, OVL_TOAST | OVL_MOD_MAP_BANNER | OVL_MODAL_DIALOG) {
                        self.workspace.update(WorkspaceMsg::ClosePeek(closed.0));
                    }
                }
                if dismiss_only {
                    continue;
                }
            }
            for event in self.input.handle(ev, &self.hits) {
                match event {
                    UiEvent::Click {
                        id: topbar::ID_MENU,
                        button: purloom_ui_core::PointerButton::Primary,
                        ..
                    } => {
                        pending_file_menu = !self.overlays.close(OVL_FILE_MENU);
                    }
                    UiEvent::Escape
                        if self.inline_edit.is_none() && self.context_menu.is_none() =>
                    {
                        self.overlays.close(OVL_FILE_MENU);
                        pending_file_menu = false;
                    }
                    _ => {}
                }
                ui_events.push(event);
            }
        }
        self.input.refresh_hover(&self.hits, &mut ui_events);
        let remaining_events =
            self.handle_w2_4_ui_events(&ui_events, &dock_l, &launcher_l, &dialog_l, &mut actions);
        let docked_pr_l = dock_l
            .as_ref()
            .and_then(|d| d.clip_editor.as_ref())
            .and_then(|c| c.docked_piano_roll.clone());
        let effective_pr_l = if pr_l.is_some() {
            pr_l.clone()
        } else {
            docked_pr_l
        };
        self.dispatch_ui_events(
            &remaining_events,
            insp_l.as_ref(),
            &arr_l,
            &effective_pr_l,
            &comp_l,
            &dock_l,
            &side_l,
            &peek_ls,
            &mut actions,
        );
        if let Some(mods) = post_shortcut_mods {
            self.input.set_modifiers(mods);
        }
        if open_preferences
            && self.active_dialog.is_none()
            && !self.command_bar_open
            && self.inline_edit.is_none()
            && !self.text_input_active()
        {
            actions.push(V2Action::OpenSettings(
                crate::dialogs_settings::SettingsTab::General,
            ));
        }

        // Tick springs & accessibility motion policy
        self.springs.policy = if self.workspace.reduced_motion {
            MotionPolicy::Instant
        } else {
            MotionPolicy::Spring
        };
        if self.workspace.theme != self.last_theme {
            self.begin_theme_transition(self.workspace.theme);
        }
        self.sync_peek_springs();
        let springs_active = self.springs.tick(safe_dt);
        let mut dock_scroll_moved = false;
        if let Some(offset) = self.springs.get(ANIM_DOCK_SCROLL) {
            if self.dock_spring_track == self.vm.selected_track_id {
                dock_scroll_moved = offset != self.vm.dock_scroll_x;
                self.vm.dock_scroll_x = offset;
                if !springs_active {
                    self.springs.remove(ANIM_DOCK_SCROLL);
                }
            } else {
                self.springs.remove(ANIM_DOCK_SCROLL);
            }
        }

        // Recover rubber-banded arranger horizontal overscroll smoothly back to 0.
        if let Some(ov_tick) = self.springs.get(ANIM_ARR_OVERSCROLL) {
            if ov_tick.abs() < 0.25 && !springs_active {
                self.vm.arranger_overscroll_tick = 0.0;
                self.springs.remove(ANIM_ARR_OVERSCROLL);
            } else {
                self.vm.arranger_overscroll_tick = f64::from(ov_tick);
            }
        }

        // Tick transient toast TTL
        if let Some(toast) = self.toast.as_mut() {
            toast.remaining_sec -= safe_dt;
            if toast.remaining_sec <= 0.0 {
                self.toast = None;
                self.springs.remove(ANIM_TOAST);
            }
        }

        // Only re-run Taffy layout if event dispatch actually changed panel geometry!
        let panel_geom_changed = self.panel_geom_signature() != geom_before;
        if panel_geom_changed {
            let show_launcher = self.launcher_open && self.vm.view_mode == ViewMode::Arrange;
            let has_clap_banner = self.clap_crash_banner.is_some();
            let bottom_collapsed = is_bottom_dock_collapsed(&self.workspace, &self.vm);
            regions = compute_shell_regions_for(
                &mut self.layout_tree,
                win,
                &self.workspace,
                show_launcher,
                self.launcher_width,
                has_clap_banner,
                bottom_collapsed,
            );
            self.last_frame_layout_passes += 1;
        }
        if panel_geom_changed || !events.is_empty() || springs_active || dock_scroll_moved {
            let top_pin_cnt = topbar::topbar_pinned_actions(&self.workspace).len();
            top_l = topbar::layout_topbar_with_pins(regions.topbar, top_pin_cnt);
            foot_l = footer::layout_footer(regions.footer, self.vm.view_mode == ViewMode::Comp);
            insp_l = regions
                .left
                .map(|r| inspector::layout_inspector_for(r, &self.vm, &self.workspace));
            side_l = regions.right.map(|r| {
                sidebar::layout_sidebar_with_scroll(r, &self.vm, &mut self.project_scroll)
            });
            dock_l = regions.bottom.map(|r| {
                device_dock::layout_dock_with_state(r, &self.vm, &self.workspace, &self.mod_dock)
            });
            arr_l = matches!(self.vm.view_mode, ViewMode::Arrange | ViewMode::Mix)
                .then(|| arranger::layout_arranger(regions.center, &self.vm));
            sel_bar_l = arr_l.as_ref().and_then(|al| {
                if self.active_dialog.is_none() && self.vm.view_mode == ViewMode::Arrange {
                    crate::selection_bar::layout_selection_bar_measured(
                        al,
                        &self.vm,
                        self.arranger_range,
                        Some(&self.workspace.pinned_actions),
                        &mut self.text,
                    )
                } else {
                    None
                }
            });
            self.sync_selection_bar_more_state(&regions, &sel_bar_l);
            pr_l = (self.vm.view_mode == ViewMode::Edit)
                .then(|| piano_roll::layout_piano_roll(regions.center, &self.vm));
            comp_l = (self.vm.view_mode == ViewMode::Comp)
                .then(|| comping::layout_comping(regions.center, &self.vm));
            launcher_l = regions
                .launcher
                .map(|lr| crate::launcher::layout_launcher(lr, &self.vm, &self.vm.launcher));
            mod_banner_rect = layout_mod_map_banner(regions.center, &self.mod_dock);
            if self.active_dialog.is_some() {
                self.sync_settings_vm_from_workspace();
            }
            dialog_l = self
                .active_dialog
                .as_ref()
                .map(|d| layout_active_dialog(win, d, &self.settings_state, &self.vm));
            peek_ls = self
                .workspace
                .peeks
                .iter()
                .map(|p| {
                    let st = self
                        .springs
                        .get(AnimKey(ANIM_PEEK_BASE ^ p.id))
                        .unwrap_or(1.0);
                    let bounds = peek_safe_bounds(&regions, p.target, &self.workspace);
                    peek::layout_peek_scaled(p, bounds, &self.vm, st)
                })
                .collect();
            pop_l = layout_active_popover(
                self.popover,
                win,
                &top_l,
                &foot_l,
                &arr_l,
                &sel_bar_l,
                &insp_l,
                &dock_l,
                &self.vm,
                &self.workspace,
            );
            actions_menu_l = self.actions_menu_open.then(|| {
                let anchor =
                    if self.actions_menu_zone == crate::actions_menu::ActionsMenuZone::Arrange {
                        sel_bar_l
                            .as_ref()
                            .and_then(|sb| {
                                sb.buttons
                                    .iter()
                                    .find(|b| b.id == crate::selection_bar::ID_SELBAR_CUSTOMIZE)
                                    .map(|b| b.rect)
                            })
                            .unwrap_or_else(|| {
                                if !top_l.actions_btn.is_empty() {
                                    top_l.actions_btn
                                } else {
                                    top_l.settings
                                }
                            })
                    } else if !top_l.actions_btn.is_empty() {
                        top_l.actions_btn
                    } else {
                        top_l.settings
                    };
                crate::actions_menu::layout_actions_menu_for_zone(
                    anchor,
                    win,
                    self.actions_menu_zone,
                )
            });
            color_l = self
                .vm
                .color_picker_open
                .then(|| {
                    insp_l
                        .as_ref()
                        .map(|il| layout_color_picker(il.swatch_rect, win))
                })
                .flatten();
            ctx_l = self
                .context_menu
                .as_ref()
                .map(|cm| clicks::popover::layout_context_menu(cm, win));
            let toast_t = self.springs.get(ANIM_TOAST).unwrap_or(1.0);
            toast_rect = self.toast.as_ref().map(|t| {
                layout_toast_rect(
                    win,
                    regions.footer,
                    foot_l.hint_rect,
                    dock_l.as_ref(),
                    &t.message,
                    &mut self.text,
                    toast_t,
                )
            });
            command_bar_l = self
                .command_bar_open
                .then(|| layout_command_bar(win, &self.vm, &mut self.text));
            self.sync_overlays(
                &peek_ls,
                &pop_l,
                &actions_menu_l,
                &ctx_l,
                &color_l,
                toast_rect,
                mod_banner_rect,
                command_bar_l.as_ref().map(|c| c.rect),
                dialog_l.as_ref().map(ActiveDialogLayout::rect),
            );
            self.sync_piano_menu(&mut pr_l, &mut dock_l);
            self.rebuild_hits(&ShellFrameLayouts {
                regions: &regions,
                top_l: &top_l,
                foot_l: &foot_l,
                insp_l: &insp_l,
                arr_l: &arr_l,
                sel_bar_l: &sel_bar_l,
                pr_l: &pr_l,
                comp_l: &comp_l,
                dock_l: &dock_l,
                side_l: &side_l,
                launcher_l: &launcher_l,
                peek_ls: &peek_ls,
                pop_l: &pop_l,
                actions_menu_l: &actions_menu_l,
                ctx_l: &ctx_l,
                color_l: &color_l,
                toast_rect,
                mod_banner_rect,
                command_bar_l: &command_bar_l,
                dialog_l: &dialog_l,
            });
        }

        let mood = if self.vm.recording {
            TransportMood::Recording
        } else if self.vm.playing {
            TransportMood::Playing
        } else {
            TransportMood::Idle
        };
        let theme = self.workspace.theme;
        let target_pal = self.workspace.active_palette();
        let effective_pal = if let Some(from_pal) = self.theme_from {
            let t = self.springs.get(ANIM_THEME_LERP).unwrap_or(1.0);
            if self.workspace.reduced_motion || t >= 0.999 || !self.springs.is_animating() {
                self.theme_from = None;
                target_pal
            } else {
                Palette::lerp(&from_pal, &target_pal, t)
            }
        } else {
            target_pal
        };
        self.last_palette = effective_pal;

        let craft = self.workspace.active_craft();
        let backdrop_time_sec = self.ambient.advance_with_mode(
            &craft,
            self.workspace.ambient_mode,
            safe_dt,
            self.vm.bpm as f32,
            mood,
            self.workspace.reduced_motion,
        );

        self.clay_budget.reset();

        let mut cmds = Vec::with_capacity(2048);
        let backdrop_img = self
            .workspace
            .custom_backdrop_image
            .as_ref()
            .map(|img| (&img.bitmap, img.fit, img.tint, img.grain));
        // Pin desk backdrop shader time to 0.0 inside static Scene commands so GPU static caches
        // stay hot while `FrameScene.backdrop_time_sec` drives live ocean wave animation.
        cmds.extend(craft.desk_commands_with_image(
            win,
            &effective_pal,
            0.0,
            self.workspace.ambient_mode,
            Some(&self.grain),
            backdrop_img,
        ));

        let mut overlay = HighFreqOverlay::default();
        let popover_opaque_over_glass = self.overlays.has_glass_below(ZLayer::Popover);
        let toast_opaque_over_glass = self.overlays.has_glass_below(ZLayer::Toast);
        let track_color = self.vm.track_color(self.vm.selected_track_id, theme);
        let draw_preview = self.active_note_draw_preview();

        {
            let mut ctx =
                PaintCtx::with_palette(theme, &effective_pal, &craft, &mut self.text, &mut cmds)
                    .with_reduce_transparency(self.workspace.reduce_transparency);

            topbar::paint_topbar(
                &mut ctx,
                regions.topbar,
                &top_l,
                &self.vm,
                &self.workspace,
                &self.input,
            );
            if let (Some(r), Some(l)) = (regions.left, &insp_l) {
                inspector::paint_inspector(&mut ctx, r, l, &self.vm, &self.workspace, &self.input);
            }
            if let Some(l) = &arr_l {
                if let Some(ph) = arranger::paint_arranger(
                    &mut ctx,
                    regions.center,
                    l,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                ) {
                    overlay.push_playhead(ph);
                }
                if let Some(edit) = &self.track_rename {
                    if let Some(rect) = edit.rect(l) {
                        edit.paint(&mut ctx, rect);
                    }
                }
                if let Some((_tid, t0, t1)) = self
                    .arranger_range
                    .filter(|(_, a, b)| (*b - *a).abs() > 1.0)
                {
                    let x0 = l
                        .viewport
                        .tick_to_x(t0.min(t1))
                        .clamp(l.timeline_rect.x, l.timeline_rect.right());
                    let x1 = l
                        .viewport
                        .tick_to_x(t0.max(t1))
                        .clamp(l.timeline_rect.x, l.timeline_rect.right());
                    if x1 > x0 + 1.0 {
                        let range_r =
                            Rect::new(x0, l.timeline_rect.y, x1 - x0, l.timeline_rect.height);
                        ctx.cmds.push(Command::Rect {
                            rect: range_r,
                            radius: 0.0,
                            color: effective_pal.select.with_alpha(0.16),
                        });
                        ctx.cmds.push(Command::Outline {
                            rect: range_r,
                            radius: 0.0,
                            width: 1.0,
                            color: effective_pal.select.with_alpha(0.65),
                        });
                    }
                }
            } else if let Some(l) = &pr_l {
                piano_roll::paint_piano_roll_with_overlay(
                    &mut ctx,
                    l,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                    draw_preview,
                    Some(&mut overlay),
                );
            } else if let Some(l) = &comp_l {
                comping::paint_comping_with_overlay(
                    &mut ctx,
                    l,
                    &self.vm,
                    &self.workspace,
                    &mut self.clay_budget,
                    &self.input,
                    Some(&mut overlay),
                );
            }
            if let Some(ll) = &launcher_l {
                crate::launcher::paint_launcher(
                    &mut ctx,
                    ll,
                    &self.vm,
                    &self.vm.launcher,
                    &self.input,
                );
            }
            if let (Some(br), Some(banner)) = (regions.clap_banner, &self.clap_crash_banner) {
                paint_clap_crash_banner(&mut ctx, br, banner, &self.input);
            }
            if let (Some(r), Some(l)) = (regions.bottom, &dock_l) {
                device_dock::paint_dock_full(
                    &mut ctx,
                    r,
                    l,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                    &self.mod_dock,
                    &self.clip_dock,
                    &self.graph_interaction,
                    Some(&mut overlay),
                );
            }
            if let (Some(r), Some(l)) = (regions.right, &mut side_l) {
                if let Some(key) = self.auditioning_browser_key.as_deref() {
                    l.cue_target = self
                        .vm
                        .browser_items
                        .iter()
                        .find(|item| sidebar::cue_key(item) == key)
                        .map(|item| item.id);
                }
                sidebar::paint_sidebar(&mut ctx, r, l, &self.vm, &self.workspace, &self.input);
            }
            foot_l.launcher_in_left_slot = self.launcher_in_left_slot;
            if toast_rect.is_some_and(|r| foot_l.hint_rect.contains(r.center())) {
                foot_l.hint_rect = Rect::ZERO;
            }
            footer::paint_footer_layers(
                &mut ctx,
                regions.footer,
                &foot_l,
                &self.vm,
                &self.workspace,
                &self.input,
                Some(&mut overlay.telemetry),
            );
            paint_splitters(
                &regions,
                &self.workspace,
                &self.input,
                &effective_pal,
                ctx.cmds,
            );
            if let Some(sbl) = &sel_bar_l {
                crate::selection_bar::paint_selection_bar(&mut ctx, sbl, &self.input, false);
            }

            for (p, pl) in self.workspace.peeks.iter().zip(peek_ls.iter()) {
                peek::paint_peek(&mut ctx, pl, p, &self.vm, &self.input);
            }
            if let Some(cl) = &color_l {
                let cur = self
                    .vm
                    .selected_clip()
                    .map(|c| c.color(theme))
                    .unwrap_or_else(|| self.vm.track_color(self.vm.selected_track_id, theme));
                let hovered_sw = (0..16)
                    .find(|&i| self.input.hovered() == Some(ID_COLOR_SWATCH_BASE.child(i as u64)));
                let _ = draw_color_picker_popover(
                    &mut ctx,
                    cl.rect,
                    cur,
                    self.vm.color_apply_to_track,
                    hovered_sw,
                    popover_opaque_over_glass,
                );
            }
            if let Some(pl) = &pop_l {
                paint_popover_menu(&mut ctx, pl, &self.input, popover_opaque_over_glass);
            }
            if let Some(aml) = &actions_menu_l {
                crate::actions_menu::paint_actions_menu(
                    &mut ctx,
                    aml,
                    &self.vm,
                    &self.workspace,
                    self.launcher_open,
                    &self.input,
                    popover_opaque_over_glass,
                );
            }
            if let Some(cl) = &ctx_l {
                clicks::popover::paint_context_menu(
                    &mut ctx,
                    cl,
                    &self.input,
                    popover_opaque_over_glass,
                );
            }
            if let Some(edit) = &self.inline_edit {
                clicks::popover::paint_inline_numeric_session(&mut ctx, edit);
            }
            if let (Some(toast), Some(tr)) = (&self.toast, toast_rect) {
                paint_toast_pill(&mut ctx, tr, toast, &self.input, toast_opaque_over_glass);
            }
            if let Some(mr) = mod_banner_rect {
                if let Some(slot) = self.mod_dock.active_mapping_slot() {
                    paint_mod_map_banner(
                        &mut ctx,
                        mr,
                        slot,
                        &self.input,
                        popover_opaque_over_glass,
                    );
                }
            }
            if let Some(cb) = &command_bar_l {
                paint_command_bar(
                    &mut ctx,
                    cb,
                    &self.vm,
                    &self.input,
                    popover_opaque_over_glass,
                );
            }
            if let (Some(dl), Some(dialog)) = (&dialog_l, &self.active_dialog) {
                paint_active_dialog(
                    &mut ctx,
                    win,
                    dl,
                    dialog,
                    &self.settings_state,
                    &self.vm,
                    &self.workspace,
                    &self.input,
                );
            }
        }

        if self.mod_dock.mapping_slot.is_some() {
            if let (Some(dl), Some(hov)) = (&dock_l, self.input.hovered()) {
                for card in &dl.cards {
                    if let Some((_, kr)) = card
                        .knob_rects
                        .iter()
                        .find(|(pid, _)| device_dock::ID_DEV_PARAM_BASE.child(*pid) == hov)
                    {
                        overlay.push_ring(*kr, 1.0, 2.5, effective_pal.select);
                    }
                }
            }
        }

        if let Some((ring_r, frac)) = self.frame_mod_ring {
            overlay.push_ring(ring_r, frac, 2.0, track_color);
        }
        if let Some(layout) = &arr_l {
            self.paint_clip_drop(layout, &mut overlay, effective_pal.select.with_alpha(0.24));
        }
        if let Some(ghost_r) = self.frame_drag_ghost {
            overlay.push_highlight(
                ghost_r,
                radius::CONTROL,
                effective_pal.select.with_alpha(0.24),
            );
        }

        let mut overlay_occluders = Vec::with_capacity(peek_ls.len() + 5);
        for pl in &peek_ls {
            if !pl.rect.is_empty() {
                overlay_occluders.push(pl.rect);
            }
        }
        if let Some(cl) = &color_l {
            if !cl.rect.is_empty() {
                overlay_occluders.push(cl.rect);
            }
        }
        if let Some(pl) = &pop_l {
            if !pl.rect.is_empty() {
                overlay_occluders.push(pl.rect);
            }
        }
        if let Some(cl) = &ctx_l {
            if !cl.rect.is_empty() {
                overlay_occluders.push(cl.rect);
            }
        }
        if self.toast.is_some() {
            if let Some(tr) = toast_rect {
                if !tr.is_empty() {
                    overlay_occluders.push(tr);
                }
            }
        }
        if let Some(cb) = &command_bar_l {
            if !cb.rect.is_empty() {
                overlay_occluders.push(cb.rect);
            }
        }
        for entry in self.overlays.iter() {
            if entry.layer >= ZLayer::FloatPeek
                && entry.id != OVL_TOAST
                && !entry.rect.is_empty()
                && !overlay_occluders.contains(&entry.rect)
            {
                overlay_occluders.push(entry.rect);
            }
        }

        let scene = Scene::from_commands(phys_w, phys_h, scale, effective_pal.desk, cmds);
        let mut frame = FrameScene::new(scene);
        if !overlay.telemetry.is_empty() {
            frame.overlay_warmup = Some(
                self.text
                    .overlay_masks("0123456789%.ms…", &type_scale::MONO_10_5),
            );
        }
        frame.overlay = overlay;
        frame.overlay_occluders = overlay_occluders;
        frame.backdrop_time_sec = backdrop_time_sec;

        let ambient_animating = craft.is_animated()
            && self.workspace.ambient_mode == AmbientMode::Calm
            && !self.workspace.reduced_motion
            && !self.vm.recording;
        let toast_active = self.toast.is_some();

        let cursor = {
            let hit_cursor = self.input.cursor(&self.hits);
            if self.mod_dock.mapping_slot.is_some()
                && matches!(hit_cursor, CursorIcon::Default | CursorIcon::Pointer)
            {
                CursorIcon::Crosshair
            } else {
                hit_cursor
            }
        };

        let playhead_color = if craft.backdrop_variant == Some(3)
            && !self.workspace.reduce_transparency
            && self.vm.view_mode == ViewMode::Arrange
        {
            Color::rgb(0xF6, 0xD5, 0x6E)
        } else {
            effective_pal.playhead
        };

        if let Some(i) = actions
            .iter()
            .position(|action| matches!(action, V2Action::CloseWindow))
        {
            actions.truncate(i + 1);
        }
        V2FrameOutput {
            frame,
            playhead_color,
            theme_epoch: self.theme_epoch,
            cursor,
            actions,
            wants_redraw: springs_active
                || dock_scroll_moved
                || self.vm.playing
                || self.vm.recording
                || ambient_animating
                || toast_active,
        }
    }

    fn sync_piano_menu(
        &mut self,
        piano: &mut Option<piano_roll::PianoRollLayout>,
        dock: &mut Option<DockLayout>,
    ) {
        let ActivePopover::PianoNotes { clip_id, docked } = self.popover else {
            return;
        };
        let layout = if docked {
            dock.as_mut()
                .and_then(|dock| dock.clip_editor.as_mut())
                .and_then(|editor| editor.docked_piano_roll.as_mut())
        } else {
            piano.as_mut()
        };
        let Some(layout) = layout
            .filter(|l| clip_id == self.vm.selected_clip_id && !l.note_selbar_more_rect.is_empty())
        else {
            self.popover = ActivePopover::None;
            return;
        };
        layout.expand_note_menu();
        self.overlays.open(
            OverlayEntry::new(
                OVL_PIANO_NOTES,
                ZLayer::Popover,
                layout.note_selbar_overflow_rect,
            )
            .anchored(layout.note_selbar_more_rect)
            .dismiss(Dismiss::TRANSIENT),
        );
    }

    fn rebuild_hits(&mut self, l: &ShellFrameLayouts<'_>) {
        self.launcher_in_left_slot = l.regions.launcher_in_left_slot;
        self.hits.begin_frame();
        if let Some(dl @ ActiveDialogLayout::Unsaved { .. }) = l.dialog_l {
            register_active_dialog_hits(dl, &mut self.hits);
            return;
        }
        if let Some(floor) = self.overlays.modal_floor() {
            self.hits.set_floor(floor);
        }
        topbar::register_topbar_hits(l.top_l, &mut self.hits);
        if let Some(insp) = l.insp_l {
            inspector::register_inspector_hits(insp, &mut self.hits);
        }
        if let Some(ll) = l.launcher_l {
            crate::launcher::register_launcher_hits(ll, &mut self.hits);
        }
        if let Some(br) = l.regions.clap_banner {
            register_clap_banner_hits(br, &mut self.hits);
        }
        if let Some(arr) = l.arr_l {
            arranger::register_arranger_hits(arr, &mut self.hits);
        }
        if let Some(sbl) = l.sel_bar_l {
            crate::selection_bar::register_selection_bar_hits(sbl, &mut self.hits);
        }
        if let Some(pr) = l.pr_l {
            piano_roll::register_piano_roll_hits(pr, &mut self.hits);
        }
        if let Some(comp) = l.comp_l {
            comping::register_comping_hits(comp, &mut self.hits);
        }
        if let Some(dock) = l.dock_l {
            device_dock::register_dock_hits(dock, &mut self.hits);
        }
        if let Some(side) = l.side_l {
            sidebar::register_sidebar_hits(side, &self.workspace, &mut self.hits);
        }
        footer::register_footer_hits(l.foot_l, &mut self.hits);
        register_splitter_hits(l.regions, &mut self.hits);
        for pl in l.peek_ls {
            peek::register_peek_hits(pl, &mut self.hits);
            register_peek_extra_hits(pl, &mut self.hits);
        }
        if let Some(pl) = l.pop_l {
            register_popover_hits(pl, &mut self.hits);
        }
        if let Some(aml) = l.actions_menu_l {
            crate::actions_menu::register_actions_menu_hits(aml, &mut self.hits);
        }
        if let Some(cl) = l.ctx_l {
            clicks::popover::register_context_menu_hits(cl, &mut self.hits);
        }
        if let Some(edit) = &self.inline_edit {
            clicks::popover::register_inline_numeric_hits(edit, &mut self.hits);
        }
        if let Some(cl) = l.color_l {
            register_color_picker_hits(cl, &mut self.hits);
        }
        if let Some(mr) = l.mod_banner_rect {
            register_mod_map_banner_hits(mr, &mut self.hits);
        }
        if let Some(cb) = l.command_bar_l {
            register_command_bar_hits(cb, &mut self.hits);
        }
        if let Some(dl) = l.dialog_l {
            register_active_dialog_hits(dl, &mut self.hits);
        }
        if let Some(tr) = l.toast_rect {
            self.hits.add(
                HitRegion::new(ID_TOAST_DISMISS, tr, Sense::CLICK)
                    .layer(ZLayer::Toast)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }

    /// None means no time selection; Some([]) is a real interval with no clips to edit.
    pub fn arranger_range_clip_ids(&self) -> Option<Vec<u64>> {
        let (track, a, b) = self.arranger_range?;
        if self.vm.view_mode != ViewMode::Arrange || (a - b).abs() <= 1.0 {
            return None;
        }
        Some(
            self.vm
                .clips
                .iter()
                .filter(|c| c.overlaps(track, a, b))
                .map(|c| c.id)
                .collect(),
        )
    }

    pub fn open_selection_bar_more(&mut self) {
        self.popover = ActivePopover::SelectionBarMore;
        self.selbar_more_ctx = None;
    }

    pub fn is_selection_bar_more_open(&self) -> bool {
        self.popover == ActivePopover::SelectionBarMore
    }

    fn sync_selection_bar_more_state(
        &mut self,
        regions: &ShellRegions,
        sel_bar_l: &Option<crate::selection_bar::SelectionBarLayout>,
    ) {
        self.selbar_folded_items = sel_bar_l
            .as_ref()
            .map(|sb| sb.folded.clone())
            .unwrap_or_default();
        if self.popover == ActivePopover::SelectionBarMore {
            let cur_ctx = SelectionBarContext {
                window_width: regions.topbar.width,
                center_width: regions.center.width,
                center_x: regions.center.x,
                clip: self.vm.selected_clip_id,
                selection: self.vm.effective_selected_clip_ids(),
                range: self.arranger_range,
            };
            let ctx_changed = self
                .selbar_more_ctx
                .as_ref()
                .is_some_and(|prev| *prev != cur_ctx);
            if ctx_changed || self.selbar_folded_items.is_empty() {
                self.popover = ActivePopover::None;
                self.selbar_more_ctx = None;
            } else if self.selbar_more_ctx.is_none() {
                self.selbar_more_ctx = Some(cur_ctx);
            }
        } else {
            self.selbar_more_ctx = None;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_overlays(
        &mut self,
        peeks: &[PeekLayout],
        popover: &Option<PopoverLayout>,
        actions_menu: &Option<crate::actions_menu::ActionsMenuLayout>,
        context_menu: &Option<clicks::popover::ContextMenuLayout>,
        color_picker: &Option<ColorPickerLayout>,
        toast_rect: Option<Rect>,
        mod_banner_rect: Option<Rect>,
        command_bar_rect: Option<Rect>,
        dialog_rect: Option<Rect>,
    ) {
        self.overlays = OverlayStack::new();
        for pl in peeks {
            let pinned = self
                .workspace
                .peeks
                .iter()
                .find(|p| p.id == pl.id)
                .is_some_and(|p| p.pinned);
            let mut entry = OverlayEntry::new(OverlayId(pl.id), ZLayer::FloatPeek, pl.rect);
            if pinned {
                entry = entry.dismiss(Dismiss::PINNED);
            }
            self.overlays.open(entry);
        }
        if let Some(cl) = color_picker {
            self.overlays.open(
                OverlayEntry::new(OVL_COLOR_PICKER, ZLayer::Popover, cl.rect)
                    .anchored(cl.anchor)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(pl) = popover {
            self.overlays.open(
                OverlayEntry::new(pl.overlay_id, ZLayer::Popover, pl.rect)
                    .anchored(pl.anchor)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(aml) = actions_menu {
            self.overlays.open(
                OverlayEntry::new(
                    crate::actions_menu::OVL_ACTIONS_MENU,
                    ZLayer::Popover,
                    aml.rect,
                )
                .anchored(aml.anchor)
                .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(cl) = context_menu {
            self.overlays.open(
                OverlayEntry::new(cl.overlay_id, ZLayer::Popover, cl.rect)
                    .anchored(cl.anchor)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(mr) = mod_banner_rect {
            self.overlays.open(
                OverlayEntry::new(OVL_MOD_MAP_BANNER, ZLayer::Popover, mr).dismiss(Dismiss::PINNED),
            );
        }
        if let Some(cbr) = command_bar_rect {
            self.overlays.open(
                OverlayEntry::new(OVL_COMMAND_BAR, ZLayer::Popover, cbr)
                    .dismiss(Dismiss::TRANSIENT),
            );
        }
        if let Some(dr) = dialog_rect {
            self.overlays.open(
                OverlayEntry::new(OVL_MODAL_DIALOG, ZLayer::Modal, dr).dismiss(Dismiss::PINNED),
            );
        }
        if let Some(tr) = toast_rect {
            self.overlays
                .open(OverlayEntry::new(OVL_TOAST, ZLayer::Toast, tr).dismiss(Dismiss::PINNED));
        }
    }
}

struct ShellFrameLayouts<'a> {
    regions: &'a ShellRegions,
    top_l: &'a TopBarLayout,
    foot_l: &'a FooterLayout,
    insp_l: &'a Option<InspectorHits>,
    arr_l: &'a Option<arranger::ArrangerLayout>,
    sel_bar_l: &'a Option<crate::selection_bar::SelectionBarLayout>,
    pr_l: &'a Option<piano_roll::PianoRollLayout>,
    comp_l: &'a Option<comping::CompLayout>,
    dock_l: &'a Option<DockLayout>,
    side_l: &'a Option<sidebar::SidebarHits>,
    launcher_l: &'a Option<crate::launcher::LauncherLayout>,
    peek_ls: &'a [PeekLayout],
    pop_l: &'a Option<PopoverLayout>,
    actions_menu_l: &'a Option<crate::actions_menu::ActionsMenuLayout>,
    ctx_l: &'a Option<clicks::popover::ContextMenuLayout>,
    color_l: &'a Option<ColorPickerLayout>,
    toast_rect: Option<Rect>,
    mod_banner_rect: Option<Rect>,
    command_bar_l: &'a Option<CommandBarLayout>,
    dialog_l: &'a Option<ActiveDialogLayout>,
}

#[allow(clippy::too_many_arguments)]
fn layout_active_popover(
    popover: ActivePopover,
    win: Rect,
    top_l: &TopBarLayout,
    foot_l: &FooterLayout,
    arr_l: &Option<arranger::ArrangerLayout>,
    sel_bar_l: &Option<crate::selection_bar::SelectionBarLayout>,
    insp_l: &Option<InspectorHits>,
    dock_l: &Option<DockLayout>,
    vm: &StudioViewModel,
    ws: &Workspace,
) -> Option<PopoverLayout> {
    let (overlay_id, anchor, raw_items, width, side) = match popover {
        ActivePopover::None | ActivePopover::PianoNotes { .. } => return None,
        ActivePopover::FileMenu => (
            OVL_FILE_MENU,
            top_l.menu,
            FILE_MENU_ITEMS
                .iter()
                .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                .collect(),
            214.0_f32,
            Side::Below,
        ),
        ActivePopover::ExportMenu => (
            OVL_EXPORT_MENU,
            top_l.export,
            EXPORT_MENU_ITEMS
                .iter()
                .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                .collect(),
            196.0_f32,
            Side::Below,
        ),
        ActivePopover::WavRateMenu => (
            OVL_WAV_RATE_MENU,
            top_l.export,
            WAV_MENU_RATES
                .iter()
                .map(|&rate| {
                    (
                        format!("{} kHz", f64::from(rate) / 1000.0),
                        "仅本次 WAV".to_owned(),
                        false,
                    )
                })
                .chain(std::iter::once((
                    "返回导出菜单".to_owned(),
                    String::new(),
                    false,
                )))
                .collect(),
            196.0_f32,
            Side::Below,
        ),
        ActivePopover::AddTrackMenu => {
            let anchor = arr_l.as_ref().map(|a| a.add_track)?;
            (
                OVL_ADD_TRACK_MENU,
                anchor,
                ADD_TRACK_MENU_ITEMS
                    .iter()
                    .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                    .collect(),
                168.0_f32,
                Side::Below,
            )
        }
        ActivePopover::AddDeviceMenu | ActivePopover::AddDeviceAtSlot(_) => {
            let (anchor, side) = match popover {
                ActivePopover::AddDeviceAtSlot(slot_pos) => {
                    let slot_anchor = dock_l.as_ref().and_then(|dl| {
                        dl.chain_insert_slots
                            .iter()
                            .find(|&&(pos, _)| pos == slot_pos)
                            .map(|&(_, r)| r)
                    })?;
                    (slot_anchor, Side::Above)
                }
                _ => (insp_l.as_ref().map(|i| i.add_device)?, Side::Right),
            };
            let raw_items: Vec<(String, String, bool)> = ADD_DEVICE_MENU_ITEMS
                .iter()
                .map(|&(l, s)| (l.to_owned(), s.to_owned(), false))
                .collect();
            let row_h = 26.0;
            let pad = 6.0;
            let split = 10_usize.min(raw_items.len());
            let max_rows = split.max(raw_items.len().saturating_sub(split)).max(1);
            let col_w = 198.0;
            let col_gap = 8.0;
            let width = pad * 2.0 + col_w * 2.0 + col_gap;
            let h = pad * 2.0 + max_rows as f32 * row_h;
            let placed = place_popover(anchor, (width, h), win, side, 6.0, 8.0);
            let mut items = Vec::with_capacity(raw_items.len());
            for (idx, (lbl, sub, active)) in raw_items.into_iter().enumerate() {
                let (col, row) = if idx < split {
                    (0, idx)
                } else {
                    (1, idx - split)
                };
                let ir = Rect::new(
                    placed.rect.x + pad + col as f32 * (col_w + col_gap),
                    placed.rect.y + pad + row as f32 * row_h,
                    col_w,
                    row_h,
                );
                items.push((ir, lbl, sub, active));
            }
            return Some(PopoverLayout {
                overlay_id: OVL_ADD_DEVICE_MENU,
                rect: placed.rect,
                anchor,
                items,
            });
        }
        ActivePopover::AddModulatorMenu(dev_id) => {
            let card = dock_l
                .as_ref()?
                .cards
                .iter()
                .find(|c| c.device_id == dev_id)?;
            let anchor = card
                .mod_strip
                .as_ref()
                .map_or(card.mod_toggle_rect, |s| s.add_btn);
            let items = ModulatorSlotKind::ALL
                .iter()
                .map(|k| (k.label().to_owned(), k.suite_kind().to_owned(), false))
                .collect();
            (
                OVL_ADD_MODULATOR_MENU,
                anchor,
                items,
                192.0_f32,
                Side::Above,
            )
        }
        ActivePopover::ThemeMenu => (
            OVL_THEME_MENU,
            top_l.preset_btn,
            THEME_MENU_ITEMS
                .iter()
                .map(|&(tid, l, s)| (l.to_owned(), s.to_owned(), ws.theme == tid))
                .collect(),
            188.0_f32,
            Side::Below,
        ),
        ActivePopover::EngineMenu => {
            let cur_sr = vm.settings.sample_rate;
            let cur_buf = vm.settings.buffer_size;
            let mut items = Vec::with_capacity(12);
            for sr in ENGINE_SAMPLE_RATES {
                let lbl = format!("首选采样率 {:.1} kHz", sr as f32 / 1000.0);
                let active = cur_sr == sr;
                items.push((
                    lbl,
                    if active {
                        "偏好".to_owned()
                    } else {
                        String::new()
                    },
                    active,
                ));
            }
            for buf in ENGINE_BUFFER_SIZES {
                let lbl = format!("首选缓冲 {buf} 帧");
                let active = cur_buf == buf;
                items.push((
                    lbl,
                    if active {
                        "偏好".to_owned()
                    } else {
                        String::new()
                    },
                    active,
                ));
            }
            let amb_sub = match ws.ambient_mode {
                AmbientMode::Off => "关闭",
                AmbientMode::Static => "静态",
                AmbientMode::Calm => "平静",
            };
            items.push((
                "背景环境动画".to_owned(),
                amb_sub.to_owned(),
                ws.ambient_mode != AmbientMode::Off,
            ));
            items.push((
                "减少动态效果".to_owned(),
                if ws.reduced_motion { "开" } else { "关" }.to_owned(),
                ws.reduced_motion,
            ));
            items.push((
                "降低透明度".to_owned(),
                if ws.reduce_transparency { "开" } else { "关" }.to_owned(),
                ws.reduce_transparency,
            ));
            (
                OVL_ENGINE_MENU,
                foot_l.engine_rect,
                items,
                228.0_f32,
                Side::Above,
            )
        }
        ActivePopover::DevicePresetMenu(dev_id) => {
            let card = dock_l
                .as_ref()?
                .cards
                .iter()
                .find(|c| c.device_id == dev_id)?;
            let dev = vm.devices.iter().find(|d| d.id == dev_id)?;
            let items = if dev.presets.is_empty() {
                vec![(dev.preset.clone(), "默认".to_owned(), true)]
            } else {
                dev.presets
                    .iter()
                    .map(|p| {
                        let active = p.name == dev.preset;
                        let sub = if p.is_user {
                            "用户".to_owned()
                        } else {
                            p.category.clone()
                        };
                        (p.name.clone(), sub, active)
                    })
                    .collect()
            };
            (
                OVL_DEVICE_PRESET_MENU,
                card.preset_rect,
                items,
                192.0_f32,
                Side::Above,
            )
        }
        ActivePopover::QuantizeMenu => {
            let anchor = insp_l.as_ref().map(|i| i.quantize_chip)?;
            let items = clicks::SNAP_DIVISIONS
                .iter()
                .map(|&div| (div.to_owned(), String::new(), vm.snap_label == div))
                .collect();
            (OVL_QUANTIZE_MENU, anchor, items, 136.0_f32, Side::Right)
        }
        ActivePopover::IoInMenu => {
            let anchor = insp_l.as_ref().map(|i| i.io_in)?;
            let cur = vm
                .selected_track()
                .map(|t| t.input_label.as_str())
                .unwrap_or("");
            let items = INPUT_OPTIONS
                .iter()
                .map(|&opt| (opt.to_owned(), String::new(), cur == opt))
                .collect();
            (OVL_IO_IN_MENU, anchor, items, 186.0_f32, Side::Right)
        }
        ActivePopover::IoMidiInMenu => {
            let anchor = insp_l.as_ref().map(|i| i.io_midi_in)?;
            let cur_midi = vm
                .selected_track()
                .map(|t| crate::snapshot::split_hybrid_input_labels(&t.input_label).0)
                .unwrap_or_default();
            let items = HYBRID_MIDI_OPTIONS
                .iter()
                .map(|&opt| (opt.to_owned(), String::new(), cur_midi == opt))
                .collect();
            (OVL_IO_MIDI_IN_MENU, anchor, items, 186.0_f32, Side::Right)
        }
        ActivePopover::IoAudioInMenu => {
            let anchor = insp_l.as_ref().map(|i| i.io_audio_in)?;
            let cur_audio = vm
                .selected_track()
                .map(|t| crate::snapshot::split_hybrid_input_labels(&t.input_label).1)
                .unwrap_or_default();
            let items = HYBRID_AUDIO_OPTIONS
                .iter()
                .map(|&opt| (opt.to_owned(), String::new(), cur_audio == opt))
                .collect();
            (OVL_IO_AUDIO_IN_MENU, anchor, items, 186.0_f32, Side::Right)
        }
        ActivePopover::IoOutMenu => {
            let anchor = insp_l.as_ref().map(|i| i.io_out)?;
            let cur = vm
                .selected_track()
                .map(|t| t.routing_label.as_str())
                .unwrap_or("");
            let items = inspector_output_options(vm)
                .into_iter()
                .map(|opt| {
                    let active = cur == opt;
                    (opt, String::new(), active)
                })
                .collect();
            (OVL_IO_OUT_MENU, anchor, items, 172.0_f32, Side::Right)
        }
        ActivePopover::AutoTargetMenu => {
            let anchor = insp_l.as_ref().map(|i| i.auto_target)?;
            let targets = inspector_auto_targets(vm);
            let cur = vm
                .selected_track()
                .map(|t| t.auto_label.as_str())
                .unwrap_or("");
            let items = targets
                .into_iter()
                .map(|t| {
                    let active = cur == t;
                    (
                        crate::snapshot::automation_label(&t).to_owned(),
                        String::new(),
                        active,
                    )
                })
                .collect();
            (OVL_AUTO_TARGET_MENU, anchor, items, 176.0_f32, Side::Right)
        }
        ActivePopover::AutoModeMenu | ActivePopover::TopBarAutoModeMenu => {
            let cur = TopBarAutoMode::from_vm(vm);
            let items = AUTO_MODE_OPTIONS
                .iter()
                .map(|&(mode, lbl, sub)| (lbl.to_owned(), sub.to_owned(), cur == mode))
                .collect();
            if popover == ActivePopover::AutoModeMenu {
                (
                    OVL_AUTO_MODE_MENU,
                    insp_l.as_ref()?.auto_mode,
                    items,
                    280.0_f32,
                    Side::Right,
                )
            } else {
                (
                    OVL_TOPBAR_AUTO_MODE_MENU,
                    top_l.auto_mode,
                    items,
                    280.0_f32,
                    Side::Below,
                )
            }
        }
        ActivePopover::SelectionBarMore => {
            let sb = sel_bar_l.as_ref()?;
            if sb.folded.is_empty() {
                return None;
            }
            let anchor = sb.more_button_rect()?;
            let items = sb
                .folded
                .iter()
                .map(|it| (it.label.to_owned(), String::new(), false))
                .collect();
            (OVL_SELBAR_MORE, anchor, items, 132.0_f32, Side::Below)
        }
    };
    let row_h = 26.0;
    let pad = 6.0;
    let h = pad * 2.0 + raw_items.len() as f32 * row_h;
    let mut placed = place_popover(anchor, (width, h), win, side, 6.0, 8.0);
    if popover == ActivePopover::SelectionBarMore {
        if let Some(cust_r) = sel_bar_l.as_ref().and_then(|sb| sb.customize_button_rect()) {
            let max_right = cust_r.right().min(win.right() - 8.0);
            if placed.rect.right() > max_right {
                placed.rect.x = (max_right - placed.rect.width).max(win.x + 8.0);
            }
        }
    }
    let mut items = Vec::with_capacity(raw_items.len());
    for (idx, (lbl, sub, active)) in raw_items.into_iter().enumerate() {
        let ir = Rect::new(
            placed.rect.x + pad,
            placed.rect.y + pad + idx as f32 * row_h,
            placed.rect.width - pad * 2.0,
            row_h,
        );
        items.push((ir, lbl, sub, active));
    }
    Some(PopoverLayout {
        overlay_id,
        rect: placed.rect,
        anchor,
        items,
    })
}

fn layout_toast_rect(
    win: Rect,
    footer: Rect,
    hint: Rect,
    dock: Option<&DockLayout>,
    message: &str,
    text: &mut TextEngine,
    anim_t: f32,
) -> Rect {
    let text_w = text.measure(message, &type_scale::BODY_12).0.ceil();
    let w = (text_w + 54.0).clamp(160.0, (win.width - 32.0).clamp(160.0, 440.0));
    if hint.width >= 160.0
        && hint.height >= 22.0
        && dock.is_some_and(|dock| {
            dock.mixer.is_some()
                || dock.cards.iter().any(|card| {
                    card.container_matrix
                        .as_ref()
                        .is_some_and(|cm| cm.well_rect.intersects(dock.body))
                })
        })
    {
        let w = w.min(hint.width);
        let h = (hint.height - 2.0).min(24.0);
        return Rect::new(hint.center().x - w * 0.5, hint.center().y - h * 0.5, w, h);
    }
    let h = 30.0;
    let x = win.center().x - w * 0.5;
    let slide = (1.0 - anim_t.clamp(0.0, 1.0)) * 12.0;
    let y =
        (footer.y - h - 10.0 + slide).clamp(win.y + 8.0, (win.bottom() - h - 8.0).max(win.y + 8.0));
    Rect::new(x, y, w, h)
}

fn layout_color_picker(anchor: Rect, win: Rect) -> ColorPickerLayout {
    let placed = place_popover(anchor, (232.0, 174.0), win, Side::Right, 8.0, 8.0);
    let rect = placed.rect;
    let pad = 12.0;
    let header_r = Rect::new(rect.x + pad, rect.y + pad, rect.width - pad * 2.0, 18.0);
    let default_btn = Rect::new(header_r.right() - 52.0, header_r.y, 52.0, header_r.height);
    let grid_y = header_r.bottom() + 8.0;
    let gap = 5.0;
    let cell = (((rect.width - pad * 2.0) - gap * 7.0) / 8.0).clamp(14.0, 26.0);
    let mut swatches = [Rect::ZERO; 16];
    for (idx, sw) in swatches.iter_mut().enumerate() {
        let row = idx / 8;
        let c = idx % 8;
        *sw = Rect::new(
            rect.x + pad + c as f32 * (cell + gap),
            grid_y + row as f32 * (cell + gap),
            cell,
            cell,
        );
    }
    let custom_y = grid_y + cell * 2.0 + gap + 10.0;
    let apply_to_track = Rect::new(
        rect.x + pad,
        custom_y + 24.0 + 8.0,
        rect.width - pad * 2.0,
        18.0,
    );
    ColorPickerLayout {
        rect,
        anchor,
        swatches,
        apply_to_track,
        default_btn,
    }
}

impl PopoverLayout {
    fn item_id(&self, index: usize) -> WidgetId {
        let base = if self.overlay_id == OVL_WAV_RATE_MENU {
            ID_WAV_RATE_ITEM_BASE
        } else {
            ID_MENU_ITEM_BASE
        };
        base.child(index as u64)
    }
}

fn register_popover_hits(layout: &PopoverLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_POPOVER_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    for (idx, (ir, _, _, _)) in layout.items.iter().enumerate() {
        hits.add(
            HitRegion::new(layout.item_id(idx), *ir, Sense::CLICK | Sense::FOCUS)
                .layer(ZLayer::Popover)
                .cursor(CursorIcon::Pointer),
        );
    }
}

fn register_color_picker_hits(layout: &ColorPickerLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_POPOVER_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    for (idx, &sr) in layout.swatches.iter().enumerate() {
        hits.add(
            HitRegion::new(ID_COLOR_SWATCH_BASE.child(idx as u64), sr, Sense::CLICK)
                .layer(ZLayer::Popover)
                .cursor(CursorIcon::Pointer),
        );
    }
    hits.add(
        HitRegion::new(ID_COLOR_APPLY_TRACK, layout.apply_to_track, Sense::CLICK)
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(ID_COLOR_DEFAULT, layout.default_btn, Sense::CLICK)
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
    );
}

fn register_peek_extra_hits(layout: &PeekLayout, hits: &mut HitStack) {
    if matches!(layout.target, PeekTarget::Crossfade(_)) {
        let len_r = Rect::new(
            layout.rect.right() - 68.0,
            layout.rect.y + 100.0,
            56.0,
            20.0,
        );
        hits.add(
            HitRegion::new(ID_PEEK_XFADE_LEN, len_r, Sense::CLICK | Sense::DRAG)
                .layer(ZLayer::FloatPeek)
                .cursor(CursorIcon::ResizeNs),
        );
    }
}

fn paint_popover_menu(
    ctx: &mut PaintCtx<'_>,
    layout: &PopoverLayout,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, pal, ctx.craft, ctx.cmds);
    for (idx, (ir, lbl, sub, active)) in layout.items.iter().enumerate() {
        let wid = layout.item_id(idx);
        let hovered = input.hovered() == Some(wid);
        let pressed = input.is_pressed(wid);
        let focused = input.focus() == Some(wid);
        if hovered || pressed || *active || focused {
            ctx.cmds.push(Command::RoundedRect {
                rect: *ir,
                radii: [radius::CONTROL; 4],
                fill: if pressed {
                    pal.sheet_3
                } else if hovered {
                    pal.select.with_alpha(0.16)
                } else {
                    pal.select.with_alpha(0.10)
                },
                border_width: if focused { 1.0 } else { 0.0 },
                border_color: if focused {
                    pal.select
                } else {
                    Color::TRANSPARENT
                },
            });
        }
        let text_w = if sub.is_empty() {
            ir.width - 16.0
        } else {
            let avail = (ir.width - 16.0).max(40.0);
            let sub_w = ctx.text.measure(sub, &type_scale::CAPTION_10).0.ceil() + 8.0;
            (avail - sub_w.min(avail * 0.65)).max(avail * 0.32)
        };
        ctx.text.draw_label(
            lbl,
            if *active {
                &type_scale::LABEL_12
            } else {
                &type_scale::BODY_12
            },
            Rect::new(ir.x + 8.0, ir.y, text_w, ir.height),
            TextAlign::Start,
            pal.ink,
            ctx.cmds,
        );
        if !sub.is_empty() {
            ctx.text.draw_label(
                sub,
                &type_scale::CAPTION_10,
                Rect::new(
                    ir.x + 8.0 + text_w,
                    ir.y,
                    (ir.width - 16.0 - text_w).max(0.0),
                    ir.height,
                ),
                TextAlign::End,
                if *active { pal.select } else { pal.muted },
                ctx.cmds,
            );
        }
    }
}

fn paint_toast_pill(
    ctx: &mut PaintCtx<'_>,
    rect: Rect,
    toast: &ToastNotice,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let accent = if toast.is_error { pal.record } else { pal.run };
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        border_color: Some(accent.with_alpha(0.75)),
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(rect, opts, pal, ctx.craft, ctx.cmds);
    ctx.cmds.push(Command::Circle {
        center: Point::new(rect.x + 14.0, rect.center().y),
        radius: 3.5,
        color: accent,
    });
    let text_r = Rect::new(
        rect.x + 24.0,
        rect.y,
        (rect.width - 48.0).max(20.0),
        rect.height,
    );
    ctx.text.draw_label(
        &toast.message,
        &type_scale::BODY_12,
        text_r,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    let close_r = Rect::new(rect.right() - 20.0, rect.center().y - 6.0, 12.0, 12.0);
    let hovered = input.hovered() == Some(ID_TOAST_DISMISS);
    draw_icon(
        Icon::Close,
        close_r,
        if hovered { pal.ink } else { pal.muted },
        ctx.cmds,
    );
}

pub(crate) fn color_picker_swatch_color(theme: ThemeId, idx: usize) -> (Color, ClipHue) {
    let palette = clip_picker_palette(theme);
    let col = palette
        .get(idx)
        .copied()
        .unwrap_or(ClipHue::Ochre.color(theme));
    let hue = ClipHue::ALL
        .get(idx % ClipHue::ALL.len())
        .copied()
        .unwrap_or(ClipHue::Ochre);
    (col, hue)
}

/// D12 collapsed height for an empty bottom dock in Arrange mode.
pub const COLLAPSED_BOTTOM_DOCK_H: f32 = 30.0;

/// Returns whether the bottom dock collapses to a single-line quiet prompt strip (D12).
pub fn is_bottom_dock_collapsed(ws: &Workspace, vm: &StudioViewModel) -> bool {
    ws.bottom_open
        && vm.view_mode == ViewMode::Arrange
        && ((ws.bottom_tab == purloom_ui_core::BottomTab::Devices && vm.devices.is_empty())
            || (ws.bottom_tab == purloom_ui_core::BottomTab::Clip && vm.selected_clip_id == 0))
}

#[derive(Clone, Copy, Debug)]
pub struct ShellRegions {
    pub topbar: Rect,
    pub left: Option<Rect>,
    pub launcher: Option<Rect>,
    pub launcher_in_left_slot: bool,
    pub clap_banner: Option<Rect>,
    pub center: Rect,
    pub bottom: Option<Rect>,
    pub right: Option<Rect>,
    pub footer: Rect,
    pub split_left: Option<Rect>,
    pub split_right: Option<Rect>,
    pub split_bottom: Option<Rect>,
}

fn peek_safe_bounds(regions: &ShellRegions, target: PeekTarget, ws: &Workspace) -> Rect {
    if matches!(target, PeekTarget::Device(_))
        && ws.bottom_tab == purloom_ui_core::BottomTab::Mixer
        && regions.center.height < 318.0
    {
        if let Some(bottom) = regions.bottom {
            return regions.center.union(bottom);
        }
    }
    regions.center
}

/// Computes canonical monoplate shell regions for tests and callers without a `StudioViewModel`.
pub fn compute_shell_regions_default(win: Rect, ws: &Workspace) -> ShellRegions {
    let mut tree = LayoutTree::new();
    compute_shell_regions_for(&mut tree, win, ws, false, 196.0, false, false)
}

/// Computes canonical monoplate shell regions including D12 dynamic empty bottom dock state.
pub fn compute_shell_regions_for_vm(
    win: Rect,
    ws: &Workspace,
    vm: &StudioViewModel,
) -> ShellRegions {
    let mut tree = LayoutTree::new();
    compute_shell_regions_for(
        &mut tree,
        win,
        ws,
        false,
        196.0,
        false,
        is_bottom_dock_collapsed(ws, vm),
    )
}

#[cfg(test)]
fn compute_shell_regions(tree: &mut LayoutTree, win: Rect, ws: &Workspace) -> ShellRegions {
    compute_shell_regions_for(tree, win, ws, false, 196.0, false, false)
}

fn sidebar_widths(width: f32, ws: &Workspace) -> (f32, f32) {
    use purloom_ui_core::workspace::{LEFT_WIDTH, RIGHT_WIDTH};

    let left = ws.left_width.min(width * 0.28);
    let right = ws.right_width.min(width * 0.28);
    if !ws.left_open || !ws.right_open {
        return (left, right);
    }
    let min_center = arranger::TRACK_HEADER_W + 8.0 * 30.0;
    let extra =
        (width - 4.0 * space::DESK_GUTTER - min_center - LEFT_WIDTH.0 - RIGHT_WIDTH.0).max(0.0);
    let left_extra = (extra * 0.5).floor();
    (
        left.min(LEFT_WIDTH.0 + left_extra),
        right.min(RIGHT_WIDTH.0 + extra - left_extra),
    )
}

fn launcher_shares_left_slot(width: f32, ws: &Workspace, launcher_width: f32) -> bool {
    let gutter = space::DESK_GUTTER;
    let (left, right) = sidebar_widths(width, ws);
    let right = if ws.right_open { right + gutter } else { 0.0 };
    let launcher = launcher_width.clamp(140.0, (width * 0.28).max(140.0));
    let center = width - 4.0 * gutter - left - right - launcher;
    arranger::selection_bar_monotonic_budget(center) < 7.0 * 64.0 + 84.0
}

fn compute_shell_regions_for(
    tree: &mut LayoutTree,
    win: Rect,
    ws: &Workspace,
    launcher_open: bool,
    launcher_width: f32,
    clap_banner_open: bool,
    bottom_collapsed: bool,
) -> ShellRegions {
    tree.clear();
    let g = space::DESK_GUTTER;
    let topbar_n = tree.leaf(sty::basis(TOPBAR_H)).expect("taffy leaf");
    let footer_n = tree.leaf(sty::basis(FOOTER_H)).expect("taffy leaf");
    let (left_width, right_width) = sidebar_widths(win.width, ws);
    let shared_slot = launcher_open && launcher_shares_left_slot(win.width, ws, launcher_width);
    let left_n =
        (ws.left_open && !shared_slot).then(|| tree.leaf(sty::basis(left_width)).expect("left"));
    let right_n = ws
        .right_open
        .then(|| tree.leaf(sty::basis(right_width)).expect("right"));
    let clap_banner_n = clap_banner_open.then(|| tree.leaf(sty::basis(32.0)).expect("clap_banner"));
    let launcher_n = launcher_open.then(|| {
        let right = if ws.right_open { right_width + g } else { 0.0 };
        let available = win.width - 3.0 * g - right - arranger::TOOLBAR_HIDE_LAUNCHER_W;
        let max_width = (win.width * 0.28).min(available).max(140.0);
        tree.leaf(sty::basis(launcher_width.clamp(140.0, max_width)))
            .expect("launcher")
    });
    let center_top_n = tree.leaf(sty::grow()).expect("center");
    let center_row_n = if let Some(ln) = launcher_n {
        let mut row_style = sty::row().gap(g);
        row_style.flex_grow = 1.0;
        row_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
        tree.node(row_style, &[ln, center_top_n])
            .expect("center_row")
    } else {
        center_top_n
    };
    const MIN_ARRANGER_VISIBLE_H: f32 = 250.0;
    let clap_h = if clap_banner_open { 32.0 + g } else { 0.0 };
    let avail_mid_h = (win.height - TOPBAR_H - FOOTER_H - g * 3.0 - clap_h).max(0.0);
    let floor_max_bottom = (avail_mid_h - MIN_ARRANGER_VISIBLE_H).max(160.0);
    let bottom_h = if bottom_collapsed {
        COLLAPSED_BOTTOM_DOCK_H
    } else {
        ws.bottom_height
            .min(win.height * 0.56)
            .min(floor_max_bottom)
    };
    let bottom_n = ws
        .bottom_open
        .then(|| tree.leaf(sty::basis(bottom_h)).expect("bottom"));

    let mut mid_children = [center_row_n; 3];
    let mut mid_len = 0;
    if let Some(bn) = clap_banner_n {
        mid_children[mid_len] = bn;
        mid_len += 1;
    }
    mid_children[mid_len] = center_row_n;
    mid_len += 1;
    if let Some(bn) = bottom_n {
        mid_children[mid_len] = bn;
        mid_len += 1;
    }
    let mut mid_style = sty::column().gap(g);
    mid_style.flex_grow = 1.0;
    mid_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
    let mid_col_n = tree
        .node(mid_style, &mid_children[..mid_len])
        .expect("mid_col");

    let mut body_children = [mid_col_n; 3];
    let mut body_len = 0;
    if let Some(ln) = left_n {
        body_children[body_len] = ln;
        body_len += 1;
    }
    body_children[body_len] = mid_col_n;
    body_len += 1;
    if let Some(rn) = right_n {
        body_children[body_len] = rn;
        body_len += 1;
    }
    let mut body_style = sty::row().pad(g).gap(g);
    body_style.flex_grow = 1.0;
    body_style.flex_basis = purloom_ui_core::layout::taffy::prelude::Dimension::length(0.0);
    let body_n = tree
        .node(body_style, &body_children[..body_len])
        .expect("body");

    let root = tree
        .node(sty::column(), &[topbar_n, body_n, footer_n])
        .expect("root");
    let _ = tree.compute(root, win);

    let left = left_n.map(|n| tree.rect(n));
    let launcher = launcher_n.map(|n| tree.rect(n));
    let clap_banner = clap_banner_n.map(|n| tree.rect(n));
    let center = tree.rect(center_top_n);
    let bottom = bottom_n.map(|n| tree.rect(n));
    let right = right_n.map(|n| tree.rect(n));

    let slop = g.max(8.0);
    ShellRegions {
        topbar: tree.rect(topbar_n),
        left,
        launcher,
        launcher_in_left_slot: shared_slot,
        clap_banner,
        center,
        bottom,
        right,
        footer: tree.rect(footer_n),
        split_left: left.map(|l| Rect::new(l.right(), l.y, slop, l.height)),
        split_right: right.map(|r| Rect::new(r.x - slop, r.y, slop, r.height)),
        split_bottom: bottom.map(|b| Rect::new(b.x, b.y - slop, b.width, slop)),
    }
}

#[derive(Clone, Debug)]
struct ShellDialogLayout {
    scan_pending: bool,
    rect: Rect,
    close_btn: Rect,
    primary_btn: Rect,
    secondary_btn: Rect,
}

#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
enum ActiveDialogLayout {
    Settings(crate::dialogs_settings::SettingsModalLayout),
    CrashRecovery(crate::dialogs_settings::CrashRecoveryModalLayout),
    Unsaved {
        rect: Rect,
        buttons: [Option<(WidgetId, Rect)>; 3],
        save_as: bool,
        temporary_inserts: bool,
    },
    PluginScan(ShellDialogLayout),
}

impl ActiveDialogLayout {
    fn rect(&self) -> Rect {
        match self {
            Self::Settings(l) => l.rect,
            Self::CrashRecovery(l) => l.rect,
            Self::Unsaved { rect, .. } => *rect,
            Self::PluginScan(l) => l.rect,
        }
    }
}

fn clap_banner_buttons(br: Rect) -> (Rect, Rect) {
    let dismiss = Rect::new((br.right() - 62.0).max(br.x), br.y + 5.0, 54.0, 22.0);
    let reload = Rect::new((dismiss.x - 74.0).max(br.x), br.y + 5.0, 68.0, 22.0);
    (reload, dismiss)
}

fn register_clap_banner_hits(br: Rect, hits: &mut HitStack) {
    let (reload, dismiss) = clap_banner_buttons(br);
    hits.add(
        HitRegion::new(ID_CLAP_BANNER_RELOAD, reload, Sense::CLICK)
            .layer(ZLayer::Dock)
            .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(ID_CLAP_BANNER_DISMISS, dismiss, Sense::CLICK)
            .layer(ZLayer::Dock)
            .cursor(CursorIcon::Pointer),
    );
}

fn paint_clap_crash_banner(
    ctx: &mut PaintCtx<'_>,
    br: Rect,
    banner: &ClapCrashBanner,
    input: &InputState,
) {
    let pal = ctx.palette;
    ctx.cmds.push(Command::RoundedRect {
        rect: br,
        radii: [radius::CARD; 4],
        fill: pal.record.with_alpha(0.14),
        border_width: 1.0,
        border_color: pal.record.with_alpha(0.75),
    });
    ctx.cmds.push(Command::Circle {
        center: Point::new(br.x + 14.0, br.center().y),
        radius: 4.0,
        color: pal.record,
    });
    let (reload, dismiss) = clap_banner_buttons(br);
    let msg = format!(
        "CLAP 插件进程异常退出: {} — {}",
        banner.plugin_name, banner.detail
    );
    let msg_r = Rect::new(
        br.x + 24.0,
        br.y,
        (reload.x - br.x - 32.0).max(40.0),
        br.height,
    );
    ctx.text.draw_label(
        &msg,
        &type_scale::BODY_12,
        msg_r,
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        reload,
        Some("重载插件"),
        None,
        PillVariant::Tinted(pal.record),
        WidgetState::from_input(ID_CLAP_BANNER_RELOAD, input),
    );
    draw_pill_button(
        ctx,
        dismiss,
        Some("忽略"),
        None,
        PillVariant::Neutral,
        WidgetState::from_input(ID_CLAP_BANNER_DISMISS, input),
    );
}

fn layout_mod_map_banner(center: Rect, mod_state: &ModulatorDockState) -> Option<Rect> {
    mod_state.active_mapping_slot()?;
    let w = 368.0_f32.min((center.width - 24.0).max(180.0));
    let x = center.center().x - w * 0.5;
    let y = center.y + 10.0;
    Some(Rect::new(x, y, w, 30.0))
}

fn register_mod_map_banner_hits(mr: Rect, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_POPOVER_BG, mr, Sense::CLICK).layer(ZLayer::Popover));
    let done_r = Rect::new((mr.right() - 58.0).max(mr.x), mr.y + 4.0, 52.0, 22.0);
    hits.add(
        HitRegion::new(ID_MOD_MAP_DONE, done_r, Sense::CLICK)
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
    );
}

fn paint_mod_map_banner(
    ctx: &mut PaintCtx<'_>,
    mr: Rect,
    slot: &device_dock::ModulatorSlotVm,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    draw_float_glass(
        mr,
        FloatGlassOptions {
            radius: radius::FLOAT,
            border_color: Some(pal.select.with_alpha(0.85)),
            opaque_over_glass,
            reduce_transparency: ctx.reduce_transparency,
            ..FloatGlassOptions::default()
        },
        pal,
        ctx.craft,
        ctx.cmds,
    );
    ctx.cmds.push(Command::Circle {
        center: Point::new(mr.x + 13.0, mr.center().y),
        radius: 3.5,
        color: pal.select,
    });
    let done_r = Rect::new((mr.right() - 58.0).max(mr.x), mr.y + 4.0, 52.0, 22.0);
    let label = format!(
        "调制映射: {} → 点击目标旋钮/推子 ({} 个目标)",
        slot.name,
        slot.targets.len()
    );
    ctx.text.draw_label(
        &label,
        &type_scale::BODY_12,
        Rect::new(
            mr.x + 22.0,
            mr.y,
            (done_r.x - mr.x - 28.0).max(20.0),
            mr.height,
        ),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        done_r,
        Some("完成"),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_MOD_MAP_DONE, input),
    );
}

impl ShellDialogSlot {
    fn is_insert_prompt(&self) -> bool {
        matches!(
            self,
            Self::TemporaryInserts
                | Self::DeleteTrackWithInsert { .. }
                | Self::HistoryWithInserts { .. }
                | Self::DisconnectedInsert { .. }
                | Self::LeaveWithDisconnectedInserts
        )
    }
}

fn layout_active_dialog(
    win: Rect,
    dialog: &ShellDialogSlot,
    settings_state: &crate::dialogs_settings::SettingsModalState,
    vm: &StudioViewModel,
) -> ActiveDialogLayout {
    match dialog {
        ShellDialogSlot::Preferences { .. } => ActiveDialogLayout::Settings(
            crate::dialogs_settings::layout_settings_modal(win, settings_state, &vm.settings),
        ),
        ShellDialogSlot::UnsavedChanges { .. }
        | ShellDialogSlot::TemporaryInserts
        | ShellDialogSlot::DeleteTrackWithInsert { .. }
        | ShellDialogSlot::HistoryWithInserts { .. }
        | ShellDialogSlot::DisconnectedInsert { .. }
        | ShellDialogSlot::LeaveWithDisconnectedInserts => {
            let temporary_inserts = dialog.is_insert_prompt();
            let w = (win.width - 40.0).clamp(260.0, 416.0);
            let h = 154.0;
            let rect = Rect::new(win.center().x - w * 0.5, win.center().y - h * 0.5, w, h);
            let bw = ((w - 48.0) / 3.0).min(88.0);
            let by = rect.bottom() - 46.0;
            let save = Rect::new(rect.right() - 16.0 - bw, by, bw, 30.0);
            let middle_w = if matches!(dialog, ShellDialogSlot::DisconnectedInsert { .. }) {
                (save.x - rect.x - 24.0).min(152.0)
            } else {
                bw
            };
            let cancel = Rect::new(save.x - middle_w - 8.0, by, middle_w, 30.0);
            let discard = Rect::new(rect.x + 16.0, by, bw, 30.0);
            ActiveDialogLayout::Unsaved {
                rect,
                buttons: if temporary_inserts {
                    [
                        Some((UNSAVED_CANCEL, save)),
                        Some((LEAVE_TEMPORARY_INSERTS, cancel)),
                        None,
                    ]
                } else {
                    [
                        Some((UNSAVED_SAVE, save)),
                        Some((UNSAVED_CANCEL, cancel)),
                        Some((UNSAVED_DISCARD, discard)),
                    ]
                },
                save_as: matches!(dialog, ShellDialogSlot::UnsavedChanges { save_as: true }),
                temporary_inserts,
            }
        }
        ShellDialogSlot::CrashRecovery { .. } => ActiveDialogLayout::CrashRecovery(
            crate::dialogs_settings::layout_crash_recovery_modal(win, &vm.crash_recovery),
        ),
        ShellDialogSlot::PluginScan { .. } => {
            let w = 520.0_f32.min((win.width - 48.0).max(260.0));
            let h = 280.0_f32.min((win.height - 64.0).max(200.0));
            let rect = Rect::new(win.center().x - w * 0.5, win.center().y - h * 0.5, w, h);
            let close_btn = Rect::new(rect.right() - 30.0, rect.y + 10.0, 20.0, 20.0);
            let primary_btn = Rect::new(rect.right() - 102.0, rect.bottom() - 40.0, 86.0, 26.0);
            let secondary_btn = Rect::new(primary_btn.x - 86.0, rect.bottom() - 40.0, 78.0, 26.0);
            ActiveDialogLayout::PluginScan(ShellDialogLayout {
                scan_pending: vm.settings.scan_pending,
                rect,
                close_btn,
                primary_btn,
                secondary_btn,
            })
        }
    }
}

fn register_active_dialog_hits(dl: &ActiveDialogLayout, hits: &mut HitStack) {
    match dl {
        ActiveDialogLayout::Settings(l) => {
            crate::dialogs_settings::register_settings_modal_hits(l, hits);
        }
        ActiveDialogLayout::CrashRecovery(l) => {
            crate::dialogs_settings::register_crash_recovery_hits(l, hits);
        }
        ActiveDialogLayout::Unsaved { buttons, .. } => {
            for &(id, rect) in buttons.iter().flatten() {
                hits.add(
                    HitRegion::new(id, rect, Sense::CLICK | Sense::FOCUS)
                        .layer(ZLayer::Modal)
                        .cursor(CursorIcon::Pointer),
                );
            }
        }
        ActiveDialogLayout::PluginScan(dl) => {
            hits.add(HitRegion::new(ID_POPOVER_BG, dl.rect, Sense::CLICK).layer(ZLayer::Modal));
            hits.add(
                HitRegion::new(ID_DIALOG_CLOSE, dl.close_btn, Sense::CLICK)
                    .layer(ZLayer::Modal)
                    .cursor(CursorIcon::Pointer),
            );
            if !dl.scan_pending {
                hits.add(
                    HitRegion::new(ID_DIALOG_PRIMARY, dl.primary_btn, Sense::CLICK)
                        .layer(ZLayer::Modal)
                        .cursor(CursorIcon::Pointer),
                );
            }
            hits.add(
                HitRegion::new(ID_DIALOG_SECONDARY, dl.secondary_btn, Sense::CLICK)
                    .layer(ZLayer::Modal)
                    .cursor(CursorIcon::Pointer),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_active_dialog(
    ctx: &mut PaintCtx<'_>,
    win: Rect,
    dl: &ActiveDialogLayout,
    dialog: &ShellDialogSlot,
    settings_state: &crate::dialogs_settings::SettingsModalState,
    vm: &StudioViewModel,
    ws: &Workspace,
    input: &InputState,
) {
    match dl {
        ActiveDialogLayout::Settings(l) => {
            crate::dialogs_settings::paint_settings_modal(
                ctx,
                l,
                settings_state,
                &vm.settings,
                ws,
                input,
            );
        }
        ActiveDialogLayout::CrashRecovery(l) => {
            crate::dialogs_settings::paint_crash_recovery_modal(ctx, l, &vm.crash_recovery, input);
        }
        ActiveDialogLayout::Unsaved {
            rect,
            buttons,
            save_as,
            temporary_inserts,
        } => {
            let pal = ctx.palette;
            ctx.cmds.push(Command::Rect {
                rect: win,
                radius: 0.0,
                color: pal.shade_2.with_alpha(0.38),
            });
            draw_sheet(
                *rect,
                radius::FLOAT,
                Some(pal.sheet),
                pal,
                ctx.craft,
                ctx.cmds,
            );
            let line = |y| Rect::new(rect.x + 18.0, rect.y + y, rect.width - 36.0, 22.0);
            let (title, subject, detail, confirm) = match dialog {
                ShellDialogSlot::DeleteTrackWithInsert { target } => (
                    "删除这条轨道和外部插件？",
                    target.as_str(),
                    "撤销可恢复轨道和已收录的状态，不会恢复现场实例。",
                    "确认删除",
                ),
                ShellDialogSlot::HistoryWithInserts { redo, target } => (
                    if *redo {
                        "重做会移除外部插件"
                    } else {
                        "撤销会移除外部插件"
                    },
                    target.as_str(),
                    "现场实例不会恢复，请先收录当前状态或并轨。",
                    if *redo {
                        "确认重做"
                    } else {
                        "确认撤销"
                    },
                ),
                ShellDialogSlot::DisconnectedInsert { target } => (
                    "外部插件失联，尚未导出",
                    target.as_str(),
                    "可返回重插。确认后请再点导出。",
                    "确认不再使用此插件",
                ),
                ShellDialogSlot::LeaveWithDisconnectedInserts => (
                    "离开后，插件失联记录将丢失",
                    "工程文件只保留已收录的插件状态。",
                    "请先在扩展设置中重新连接或检查。",
                    "仍然离开",
                ),
                ShellDialogSlot::TemporaryInserts => (
                    "离开后，现场插件会断开",
                    "只有已收录的状态可以在重开后手动连接。",
                    "请在扩展设置中收录改动，或先并轨到新音轨。",
                    "仍然继续",
                ),
                _ => {
                    let detail = if *save_as {
                        "请另存到空文件夹。不保存会丢失本次更改。"
                    } else {
                        "如果不保存，上次保存后的更改会丢失。"
                    };
                    (
                        "要保存当前工程的更改吗？",
                        vm.project_title.as_str(),
                        detail,
                        "",
                    )
                }
            };
            ctx.text.draw_label(
                title,
                &type_scale::TITLE_15,
                line(15.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            ctx.text.draw_label(
                subject,
                &type_scale::BODY_12,
                line(43.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            ctx.text.draw_label(
                detail,
                &type_scale::BODY_12,
                line(65.0),
                TextAlign::Start,
                pal.muted,
                ctx.cmds,
            );
            for &(id, button) in buttons.iter().flatten() {
                let (label, tone) = match id {
                    UNSAVED_CANCEL if *temporary_inserts => ("返回工程", PillVariant::Primary),
                    LEAVE_TEMPORARY_INSERTS => (confirm, PillVariant::Neutral),
                    UNSAVED_SAVE => (
                        if *save_as { "另存为…" } else { "保存" },
                        PillVariant::Primary,
                    ),
                    UNSAVED_CANCEL => ("取消", PillVariant::Neutral),
                    _ => ("不保存", PillVariant::Ghost),
                };
                draw_pill_button(
                    ctx,
                    button,
                    Some(label),
                    None,
                    tone,
                    WidgetState::from_input(id, input),
                );
            }
        }
        ActiveDialogLayout::PluginScan(dl) => {
            let pal = ctx.palette;
            ctx.cmds.push(Command::Rect {
                rect: win,
                radius: 0.0,
                color: pal.shade_2.with_alpha(0.38),
            });
            draw_sheet(
                dl.rect,
                radius::FLOAT,
                Some(pal.sheet),
                pal,
                ctx.craft,
                ctx.cmds,
            );
            ctx.text.draw_label(
                "VST3 / CLAP 插件扫描",
                &type_scale::TITLE_15,
                Rect::new(
                    dl.rect.x + 16.0,
                    dl.rect.y + 10.0,
                    dl.rect.width - 56.0,
                    24.0,
                ),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            let close_hov = input.hovered() == Some(ID_DIALOG_CLOSE);
            draw_icon(
                Icon::Close,
                dl.close_btn.inflate(-4.0),
                if close_hov { pal.ink } else { pal.muted },
                ctx.cmds,
            );
            let well_r = Rect::new(
                dl.rect.x + 16.0,
                dl.rect.y + 46.0,
                dl.rect.width - 32.0,
                (dl.primary_btn.y - dl.rect.y - 60.0).max(80.0),
            );
            draw_well(well_r, radius::CARD, Some(pal.well), pal, ctx.cmds);
            let status = match dialog {
                ShellDialogSlot::PluginScan { status } => status.as_str(),
                _ => "",
            };
            ctx.text.draw_label(
                status,
                &type_scale::BODY_12,
                well_r.inflate(-12.0),
                TextAlign::Start,
                pal.ink,
                ctx.cmds,
            );
            draw_pill_button(
                ctx,
                dl.secondary_btn,
                Some(if dl.scan_pending {
                    "取消扫描"
                } else {
                    "关闭"
                }),
                None,
                PillVariant::Neutral,
                WidgetState::from_input(ID_DIALOG_SECONDARY, input),
            );
            draw_pill_button(
                ctx,
                dl.primary_btn,
                Some(if dl.scan_pending {
                    "扫描中…"
                } else {
                    "重新扫描"
                }),
                None,
                PillVariant::Primary,
                WidgetState::from_input(ID_DIALOG_PRIMARY, input).disabled(dl.scan_pending),
            );
        }
    }
}

impl V2Workbench {
    fn cancel_graph_interaction(&mut self, actions: &mut Vec<V2Action>) -> bool {
        if let Some(drag) = self.graph_interaction.dragging_node.take() {
            if self.input.captured()
                == Some(crate::modular_graph::ID_GRAPH_NODE_BASE.child(drag.node_id))
            {
                self.input.release_capture();
            }
            actions.push(V2Action::MoveGraphNode {
                owner_id: drag.owner_device_id,
                node_id: drag.node_id,
                x: drag.start_world.x,
                y: drag.start_world.y,
                phase: ControlPhase::Cancel,
            });
            return true;
        }
        self.graph_interaction.connecting.take().is_some()
    }

    fn handle_w2_4_ui_events(
        &mut self,
        ui_events: &[UiEvent],
        dock_l: &Option<DockLayout>,
        launcher_l: &Option<crate::launcher::LauncherLayout>,
        dialog_l: &Option<ActiveDialogLayout>,
        actions: &mut Vec<V2Action>,
    ) -> Vec<UiEvent> {
        let mut pass_through = Vec::with_capacity(ui_events.len());
        let graph = dock_l.as_ref().and_then(|dock| dock.modular_graph.as_ref());
        if self
            .graph_interaction
            .dragging_node
            .as_ref()
            .is_some_and(|drag| {
                !self.workspace.bottom_open
                    || graph.is_none_or(|g| {
                        g.owner_device_id != drag.owner_device_id
                            || !g.nodes.iter().any(|node| node.node_id == drag.node_id)
                    })
            })
        {
            self.cancel_graph_interaction(actions);
        }
        let Some(dock) = dock_l.as_ref() else {
            for &ev in ui_events {
                if let UiEvent::Press { pos, .. } = ev {
                    self.last_press_pos = Some(pos);
                }
                if !self.try_handle_non_dock_w2_4_event(ev, launcher_l, dialog_l, actions) {
                    pass_through.push(ev);
                }
            }
            return pass_through;
        };

        for &ev in ui_events {
            if let UiEvent::Press { pos, .. } = ev {
                self.last_press_pos = Some(pos);
            }
            if self.try_handle_non_dock_w2_4_event(ev, launcher_l, dialog_l, actions) {
                continue;
            }
            if self.try_handle_dock_w2_4_event(ev, dock, actions) {
                continue;
            }
            pass_through.push(ev);
        }
        pass_through
    }

    fn apply_settings_ui_action(
        &mut self,
        act: crate::dialogs_settings::SettingsUiAction,
        actions: &mut Vec<V2Action>,
    ) {
        use crate::dialogs_settings::SettingsUiAction as SA;
        if matches!(
            act,
            SA::ToggleDefaultClapPaths
                | SA::RemoveClapSearchPath(_)
                | SA::AddPluginSearchPath
                | SA::RemovePluginSearchPath { .. }
                | SA::RescanClapPlugins
                | SA::InsertScannedPlugin(_)
        ) && (self.vm.settings.plugin_controls_busy()
            || actions.iter().any(|a| {
                matches!(
                    a,
                    V2Action::ToggleDefaultClapPaths
                        | V2Action::RemoveClapSearchPath(_)
                        | V2Action::AddPluginSearchPath
                        | V2Action::RemovePluginSearchPath { .. }
                        | V2Action::RescanClapPlugins
                        | V2Action::InsertScannedPlugin(_)
                )
            }))
        {
            return;
        }
        match act {
            SA::CloseModal => self.close_dialog(),
            SA::SelectTab(tab) => {
                let idx = crate::dialogs_settings::SettingsTab::ALL
                    .iter()
                    .position(|&t| t == tab)
                    .unwrap_or(0) as u8;
                self.active_dialog = Some(ShellDialogSlot::Preferences { active_tab: idx });
            }
            SA::ToggleAutosave(v) => {
                self.vm.settings.autosave_enabled = v;
                actions.push(V2Action::ToggleAutosave(v));
            }
            SA::CycleAutosaveInterval => actions.push(V2Action::CycleAutosaveInterval),
            SA::ToggleAutoRecovery(v) => {
                self.vm.settings.auto_recovery_enabled = v;
                actions.push(V2Action::ToggleAutoRecovery(v));
            }
            SA::ToggleWelcomeOnStartup(v) => {
                self.vm.settings.welcome_on_startup = v;
                actions.push(V2Action::ToggleWelcomeOnStartup(v));
            }
            SA::ToggleDefaultClipFades(v) => {
                self.vm.settings.default_clip_fades = v;
                actions.push(V2Action::ToggleDefaultClipFades(v));
            }
            SA::CycleAudioDriver => actions.push(V2Action::CycleAudioDriver),
            SA::CycleOutputDevice => actions.push(V2Action::CycleOutputDevice),
            SA::SetSampleRate(sr) => {
                actions.push(V2Action::SetAudioSampleRate(sr));
            }
            SA::SetBufferSize(buf) => {
                actions.push(V2Action::SetAudioBufferSize(buf));
            }
            SA::AdjustMetronomeVolumeDb(db) => {
                self.vm.settings.metronome_volume_db = db;
                actions.push(V2Action::AdjustMetronomeVolumeDb(db));
            }
            SA::ToggleMetronomeMute => {
                self.vm.settings.metronome_muted = !self.vm.settings.metronome_muted;
                actions.push(V2Action::ToggleMetronomeMute);
            }
            SA::CycleMetronomeRouting => actions.push(V2Action::CycleMetronomeRouting),
            SA::CycleCountInBars => actions.push(V2Action::CycleCountInBars),
            SA::CycleDagWorkers => actions.push(V2Action::CycleDagWorkers),
            SA::SelectShortcutScope(_) | SA::ClearShortcutSearch | SA::BeginShortcutCapture(_) => {}
            SA::ResetShortcut(id) => actions.push(V2Action::ResetShortcut(id)),
            SA::ResetAllShortcuts => actions.push(V2Action::ResetAllShortcuts),
            SA::SetTheme(tid) => {
                self.vm.settings.active_theme = tid;
                self.switch_theme_animated(tid);
                self.sync_settings_vm_from_workspace();
                actions.push(V2Action::SetTheme(tid));
            }
            SA::ApplyCuratedTheme(kind) => {
                let loaded = kind.load();
                self.workspace.update(WorkspaceMsg::SetControlCraft(None));
                self.set_theme_pack(Some(loaded));
                actions.push(V2Action::ApplyCuratedTheme(kind));
            }
            SA::SetControlCraft(craft) => {
                self.workspace.update(WorkspaceMsg::SetControlCraft(craft));
                self.vm.settings.control_craft = craft;
                actions.push(V2Action::SetControlCraft(craft));
            }
            SA::SetBackdropPreset(preset) => {
                self.apply_backdrop_preset(preset);
                actions.push(V2Action::SetBackdropPreset(preset));
            }
            SA::PickCustomBackdropImage => {
                actions.push(V2Action::SetCustomBackdropImage { path: None });
            }
            SA::ImportCustomTheme => {
                actions.push(V2Action::ImportCustomTheme { path: None });
            }
            SA::CreateThemeFromCurrent => {
                actions.push(V2Action::CreateThemeFromCurrent);
            }
            SA::CycleAmbientMode => {
                let next = match self.workspace.ambient_mode {
                    AmbientMode::Off => AmbientMode::Static,
                    AmbientMode::Static => AmbientMode::Calm,
                    AmbientMode::Calm => AmbientMode::Off,
                };
                self.workspace.ambient_mode = next;
                self.vm.settings.ambient_mode = next;
                actions.push(V2Action::CycleAmbientMode);
            }
            SA::ToggleReducedMotion => {
                self.workspace.reduced_motion = !self.workspace.reduced_motion;
                self.vm.settings.reduced_motion = self.workspace.reduced_motion;
                actions.push(V2Action::ToggleReducedMotion);
            }
            SA::ToggleReduceTransparency => {
                self.workspace.reduce_transparency = !self.workspace.reduce_transparency;
                self.vm.settings.reduce_transparency = self.workspace.reduce_transparency;
                actions.push(V2Action::ToggleReduceTransparency);
            }
            SA::ToggleDefaultClapPaths => actions.push(V2Action::ToggleDefaultClapPaths),
            SA::RemoveClapSearchPath(idx) => actions.push(V2Action::RemoveClapSearchPath(idx)),
            SA::AddPluginSearchPath => actions.push(V2Action::AddPluginSearchPath),
            SA::RemovePluginSearchPath { index, path } => {
                actions.push(V2Action::RemovePluginSearchPath { index, path })
            }
            SA::RescanClapPlugins => actions.push(V2Action::RescanClapPlugins),
            SA::InsertScannedPlugin(ticket) => actions.push(V2Action::InsertScannedPlugin(ticket)),
            SA::SnapshotExternalInsert { track, slot_id } => {
                actions.push(V2Action::SnapshotExternalInsert { track, slot_id })
            }
            SA::RestoreSavedInsert { track, slot_id } => {
                actions.push(V2Action::RestoreSavedInsert { track, slot_id })
            }
            SA::ForgetSavedInsert { track, slot_id } => {
                actions.push(V2Action::ForgetSavedInsert { track, slot_id })
            }
            SA::ReleaseInsertConflict(track, slot_id, conflict) => {
                actions.push(V2Action::ReleaseInsertConflict {
                    track,
                    slot_id,
                    live_track: conflict.live_track,
                    live_slot: conflict.live_slot,
                    epoch: conflict.epoch,
                    revision: conflict.revision,
                });
            }
            SA::ReloadClapWorker(slot) | SA::CrashBannerReload(slot) => {
                actions.push(V2Action::ReloadClapWorker(slot));
            }
            SA::UnquarantineClapPlugin(path) => {
                actions.push(V2Action::UnquarantineClapPlugin(path));
            }
            SA::RecoverLastSession => {
                self.close_dialog();
                actions.push(V2Action::RecoverLastSession);
            }
            SA::DiscardRecovery => {
                self.close_dialog();
                actions.push(V2Action::DiscardRecovery);
            }
            SA::CrashBannerBypass(slot) => actions.push(V2Action::BypassClapSlot(slot)),
            SA::CrashBannerToggleDetails => {
                self.vm.clap_crash_banner.details_open = !self.vm.clap_crash_banner.details_open;
            }
            SA::CrashBannerDismiss => {
                self.clap_crash_banner = None;
                self.vm.clap_crash_banner.visible = false;
            }
        }
    }

    fn try_handle_non_dock_w2_4_event(
        &mut self,
        ev: UiEvent,
        launcher_l: &Option<crate::launcher::LauncherLayout>,
        dialog_l: &Option<ActiveDialogLayout>,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        match ev {
            UiEvent::Click { id, .. } if id == ID_MOD_MAP_DONE => {
                self.mod_dock.mapping_slot = None;
                true
            }
            UiEvent::Click { id, .. } if id == ID_CLAP_BANNER_DISMISS => {
                self.clap_crash_banner = None;
                true
            }
            UiEvent::Click { id, .. } if id == ID_CLAP_BANNER_RELOAD => {
                if let Some(b) = self.clap_crash_banner.take() {
                    self.show_notice(format!("正在请求重载 CLAP 插件 {}", b.plugin_name), false);
                    actions.push(V2Action::ReloadClapWorker(b.device_id));
                }
                true
            }
            UiEvent::Click { id, button, .. } => {
                if let Some(dl) = dialog_l {
                    match dl {
                        ActiveDialogLayout::Settings(sl) => {
                            if button != purloom_ui_core::PointerButton::Primary
                                && (sl.is_plugin_folder_control(id)
                                    || sl.clap_rows.iter().any(|row| row.is_insert(id)))
                            {
                                return true;
                            }
                            if button != purloom_ui_core::PointerButton::Primary
                                && sl
                                    .selected_insert
                                    .as_ref()
                                    .is_some_and(|row| row.has_button(id))
                                && self
                                    .vm
                                    .settings
                                    .selected_insert
                                    .as_ref()
                                    .is_some_and(|v| v.conflict.is_some())
                            {
                                return true;
                            }
                            if let Some(act) = crate::dialogs_settings::handle_settings_modal_click(
                                id,
                                &mut self.settings_state,
                                sl,
                                &self.vm.settings,
                            ) {
                                self.apply_settings_ui_action(act, actions);
                                return true;
                            }
                            return true;
                        }
                        ActiveDialogLayout::CrashRecovery(_)
                        | ActiveDialogLayout::Unsaved { .. } => return true,
                        ActiveDialogLayout::PluginScan(_) => {
                            if id == ID_DIALOG_CLOSE || id == ID_DIALOG_SECONDARY {
                                self.close_dialog();
                                return true;
                            }
                            if id == ID_DIALOG_PRIMARY {
                                self.apply_settings_ui_action(
                                    crate::dialogs_settings::SettingsUiAction::RescanClapPlugins,
                                    actions,
                                );
                            }
                            return true;
                        }
                    }
                }
                if let Some(ll) = launcher_l {
                    if id == crate::launcher::ID_LAUNCHER_QUANTIZE {
                        self.vm.launcher.quantize = self.vm.launcher.quantize.next();
                        actions.push(V2Action::SetLaunchQuantize(
                            self.vm.launcher.quantize.label().to_owned(),
                        ));
                        return true;
                    }
                    if id == crate::launcher::ID_LAUNCHER_STOP_ALL {
                        actions.push(V2Action::StopAllLauncherClips);
                        return true;
                    }
                    if id == crate::launcher::ID_LAUNCHER_RETURN_ALL {
                        actions.push(V2Action::ReturnAllToArranger);
                        return true;
                    }
                    if id == crate::launcher::ID_LAUNCHER_ADD_SCENE {
                        let next_scene = self.vm.launcher.scenes.len() as u32;
                        self.vm
                            .launcher
                            .scenes
                            .push(crate::launcher::LauncherSceneVm {
                                scene: next_scene,
                                name: format!("S{}", next_scene + 1),
                                color: None,
                                playing: false,
                                queued: false,
                            });
                        return true;
                    }
                    for sc in &ll.scenes {
                        if id == crate::launcher::ID_LAUNCHER_SCENE_BASE.child(sc.scene as u64) {
                            actions.push(V2Action::LaunchLauncherScene(sc.scene));
                            return true;
                        }
                    }
                    for row in &ll.rows {
                        if id == crate::launcher::ID_LAUNCHER_TRACK_STOP_BASE.child(row.track_id) {
                            actions.push(V2Action::StopLauncherTrack(row.track_id));
                            return true;
                        }
                        if id == crate::launcher::ID_LAUNCHER_RETURN_TRACK_BASE.child(row.track_id)
                        {
                            actions.push(V2Action::ReturnTrackToArranger(row.track_id));
                            return true;
                        }
                    }
                    for cell in &ll.cells {
                        if id == crate::launcher::slot_widget_id(cell.track_id, cell.scene) {
                            self.vm.launcher.selected_slot = Some((cell.track_id, cell.scene));
                            actions.push(V2Action::LaunchLauncherSlot {
                                track_id: cell.track_id,
                                scene: cell.scene,
                            });
                            return true;
                        }
                    }
                }
                if let ActivePopover::AddModulatorMenu(dev_id) = self.popover {
                    for (idx, kind) in ModulatorSlotKind::ALL.iter().enumerate() {
                        if id == ID_MENU_ITEM_BASE.child(idx as u64) {
                            self.mod_dock.add_slot(dev_id, *kind);
                            self.popover = ActivePopover::None;
                            return true;
                        }
                    }
                }
                false
            }
            _ => false,
        }
    }

    fn activate_container_pager(&mut self, dock: &DockLayout, id: WidgetId) -> bool {
        for card in &dock.cards {
            let Some(matrix) = &card.container_matrix else {
                continue;
            };
            for page in &matrix.pagers {
                for (i, &(button, _, _, target)) in page.buttons.iter().enumerate() {
                    if id != button {
                        continue;
                    }
                    if let Some(start) = target {
                        self.mod_dock
                            .container_pages
                            .insert((card.device_id, page.layer), start);
                        if (start == 0 || start == page.last_start)
                            && self.input.focus() == Some(id)
                        {
                            self.input
                                .set_focus(Some(page.buttons[1 - i].0), &mut Vec::new());
                        }
                    }
                    return true;
                }
            }
        }
        false
    }

    fn try_handle_dock_w2_4_event(
        &mut self,
        ev: UiEvent,
        dock: &DockLayout,
        actions: &mut Vec<V2Action>,
    ) -> bool {
        match ev {
            UiEvent::Key {
                focus: Some(id),
                key: Key::Delete,
                ..
            } if device_dock::dock_focus_target(dock, id).is_some() => true,
            UiEvent::Key {
                focus: Some(id),
                key: Key::Enter,
                mods,
            } if mods == Default::default() => {
                if let Some(tab) = device_dock::dock_tab(id) {
                    self.workspace.update(WorkspaceMsg::SetBottomTab(tab));
                    return true;
                }
                self.activate_container_pager(dock, id)
                    || self.show_layer_effect_menu(id, dock, true)
                    || self.edit_layer_gain(id)
            }
            UiEvent::Click {
                id,
                click_count,
                button: purloom_ui_core::PointerButton::Primary,
            } => {
                if self.activate_container_pager(dock, id)
                    || self.show_layer_effect_menu(id, dock, false)
                {
                    return true;
                }
                if id == device_dock::ID_MOD_DOCK_TOGGLE {
                    let dev_id = self.vm.selected_device_id;
                    if dev_id != 0 {
                        self.mod_dock.toggle_expand(dev_id);
                    } else if let Some(first) = dock.cards.first() {
                        self.mod_dock.toggle_expand(first.device_id);
                    }
                    return true;
                }
                for card in &dock.cards {
                    if id == device_dock::ID_DEV_MOD_TOGGLE_BASE.child(card.device_id) {
                        self.mod_dock.toggle_expand(card.device_id);
                        return true;
                    }
                    if id == device_dock::ID_MOD_ADD_BTN_BASE.child(card.device_id) {
                        self.mod_dock.ensure_expanded(card.device_id);
                        self.popover = ActivePopover::AddModulatorMenu(card.device_id);
                        return true;
                    }
                }
                for slot in &self.mod_dock.slots.clone() {
                    if id == device_dock::ID_MOD_MAP_BTN_BASE.child(slot.slot_id) {
                        self.mod_dock
                            .toggle_mapping(slot.source_device_id, slot.slot_id);
                        return true;
                    }
                    if id == device_dock::ID_MOD_REMOVE_BTN_BASE.child(slot.slot_id) {
                        let removed_targets = self.mod_dock.remove_slot(slot.slot_id);
                        for t in removed_targets {
                            if let Some(dev) =
                                self.vm.devices.iter_mut().find(|d| d.id == t.device_id)
                            {
                                if let Some(p) = dev.params.iter_mut().find(|p| p.id == t.param_id)
                                {
                                    p.mod_range = None;
                                }
                            }
                        }
                        return true;
                    }
                    if id == device_dock::ID_MOD_CHIP_BASE.child(slot.slot_id) {
                        self.mod_dock.selected_slot = Some((slot.source_device_id, slot.slot_id));
                        return true;
                    }
                    if id == device_dock::ID_MOD_DEPTH_BASE.child(slot.slot_id) {
                        if click_count >= 2 {
                            self.mod_dock.assign_target(
                                slot.slot_id,
                                slot.targets
                                    .first()
                                    .map_or(slot.source_device_id, |t| t.device_id),
                                slot.targets.first().map_or(0, |t| t.param_id),
                                slot.targets
                                    .first()
                                    .map_or_else(String::new, |t| t.param_key.clone()),
                                slot.targets
                                    .first()
                                    .map_or_else(String::new, |t| t.param_label.clone()),
                                0.0,
                            );
                        }
                        return true;
                    }
                }
                // Cross-device & Track Mixer Modulate-Map target assignment click
                if let Some((_src_dev, slot_id)) = self.mod_dock.mapping_slot {
                    for card in &dock.cards {
                        for &(param_id, _kr) in &card.knob_rects {
                            if device_dock::ID_DEV_PARAM_BASE.child(param_id) == id {
                                let (pkey, plbl) = self
                                    .vm
                                    .devices
                                    .iter()
                                    .find(|d| d.id == card.device_id)
                                    .and_then(|d| d.params.iter().find(|dp| dp.id == param_id))
                                    .map_or_else(
                                        || {
                                            (
                                                format!("param.{param_id}"),
                                                format!("Param {param_id}"),
                                            )
                                        },
                                        |dp| (dp.key.clone(), dp.label.clone()),
                                    );
                                self.mod_dock.assign_target(
                                    slot_id,
                                    card.device_id,
                                    param_id,
                                    pkey,
                                    plbl,
                                    0.35,
                                );
                                if let Some(dev) =
                                    self.vm.devices.iter_mut().find(|d| d.id == card.device_id)
                                {
                                    if let Some(param) =
                                        dev.params.iter_mut().find(|dp| dp.id == param_id)
                                    {
                                        param.mod_range = Some(0.35);
                                    }
                                }
                                return true;
                            }
                        }
                    }
                    if let Some(mixer) = &dock.mixer {
                        for st in &mixer.strips {
                            let mixer_target =
                                if id == crate::mixer::ID_MIX_PAN_BASE.child(st.track_id) {
                                    Some((1_u64, "mix.pan", "声像"))
                                } else if id == crate::mixer::ID_MIX_FX_BASE.child(st.track_id) {
                                    Some((2_u64, "mix.fx", "发送 FX"))
                                } else if id == crate::mixer::ID_MIX_ROOM_BASE.child(st.track_id) {
                                    Some((3_u64, "mix.room", "发送 Room"))
                                } else if id == crate::mixer::ID_MIX_FADER_BASE.child(st.track_id) {
                                    Some((4_u64, "mix.gain", "推子电平"))
                                } else {
                                    None
                                };
                            if let Some((pid, pkey, plbl)) = mixer_target {
                                self.mod_dock.assign_target(
                                    slot_id,
                                    st.track_id,
                                    pid,
                                    pkey.to_owned(),
                                    plbl.to_owned(),
                                    0.25,
                                );
                                return true;
                            }
                        }
                    }
                }
                // D04 / D17 Inline Modular Graph clicks & toggles
                if let Some(gl) = &dock.modular_graph {
                    let owner_id = gl.owner_device_id;
                    if id == crate::modular_graph::ID_GRAPH_BACK_TO_SURFACE {
                        self.vm.open_device_graph_id = None;
                        actions.push(V2Action::SetDeviceGraphView(None));
                        return true;
                    }
                    if id == crate::modular_graph::ID_GRAPH_AUTO_LAYOUT {
                        for (idx, n) in gl.nodes.iter().enumerate() {
                            let col = (idx % 4) as f32;
                            let row = (idx / 4) as f32;
                            actions.push(V2Action::MoveGraphNode {
                                owner_id,
                                node_id: n.node_id,
                                x: 140.0 + col * 170.0,
                                y: 36.0 + row * 94.0,
                                phase: ControlPhase::End,
                            });
                        }
                        return true;
                    }
                    for &(idx, _) in &gl.add_btns {
                        if id == crate::modular_graph::ID_GRAPH_ADD_BASE.child(idx as u64) {
                            let kind = crate::modular_graph::GRAPH_QUICK_MODULES[idx].1.to_owned();
                            let count = gl.nodes.len() as f32;
                            actions.push(V2Action::AddGraphNode {
                                owner_id,
                                kind,
                                x: 140.0 + (count % 4.0) * 150.0,
                                y: 36.0 + (count / 4.0).floor() * 88.0,
                            });
                            return true;
                        }
                    }
                    for n in &gl.nodes {
                        if id == crate::modular_graph::ID_GRAPH_NODE_DEL_BASE.child(n.node_id) {
                            actions.push(V2Action::RemoveGraphNode {
                                owner_id,
                                node_id: n.node_id,
                            });
                            return true;
                        }
                    }
                    for w in &gl.wires {
                        if id == crate::modular_graph::ID_GRAPH_WIRE_BASE.child(w.wire_id) {
                            actions.push(V2Action::DisconnectGraphPorts {
                                owner_id,
                                wire_id: w.wire_id,
                            });
                            return true;
                        }
                    }
                }
                for card in &dock.cards {
                    if id == device_dock::ID_DEV_GRAPH_TOGGLE_BASE.child(card.device_id) {
                        let target = if self.vm.open_device_graph_id == Some(card.device_id) {
                            None
                        } else {
                            Some(card.device_id)
                        };
                        self.vm.open_device_graph_id = target;
                        actions.push(V2Action::SetDeviceGraphView(target));
                        return true;
                    }
                    if id == device_dock::ID_DEV_WRAP_CONTAINER_BASE.child(card.device_id) {
                        actions.push(V2Action::WrapDeviceInContainer {
                            track_id: self.vm.selected_track_id,
                            device_id: card.device_id,
                        });
                        return true;
                    }
                    if let Some(cm) = &card.container_matrix {
                        for cell in &cm.cells {
                            if id
                                == device_dock::ID_CONTAINER_CELL_BASE
                                    .child((card.device_id << 24) ^ cell.node_id)
                            {
                                actions.push(V2Action::ToggleContainerCellBypass {
                                    owner_id: card.device_id,
                                    node_id: cell.node_id,
                                });
                                return true;
                            }
                        }
                        for &(li, _) in &cm.add_stage_btns {
                            if id
                                == device_dock::ID_CONTAINER_ADD_STAGE_BASE
                                    .child((card.device_id << 8) | li as u64)
                            {
                                self.mod_dock
                                    .container_pages
                                    .insert((card.device_id, Some(li)), usize::MAX);
                                actions.push(V2Action::AppendContainerSerialStage {
                                    owner_id: card.device_id,
                                    layer_index: li,
                                    module_kind: String::new(),
                                });
                                return true;
                            }
                        }
                        if id == device_dock::ID_CONTAINER_ADD_LAYER_BASE.child(card.device_id) {
                            self.mod_dock
                                .container_pages
                                .insert((card.device_id, None), usize::MAX);
                            actions.push(V2Action::AddContainerParallelLayer {
                                owner_id: card.device_id,
                                module_kind: String::new(),
                            });
                            return true;
                        }
                        if click_count >= 2 && !self.input.mods.ctrl && !self.input.mods.meta {
                            for row in &cm.rows {
                                if let Some((gid, _)) = row.gain_knob {
                                    if id
                                        == device_dock::ID_CONTAINER_LAYER_GAIN_BASE
                                            .child((card.device_id << 24) ^ gid)
                                    {
                                        let unity = crate::snapshot::CONTAINER_UNITY_GAIN_NORM;
                                        let Some(layer) = self
                                            .vm
                                            .devices
                                            .iter_mut()
                                            .find(|d| d.id == card.device_id)
                                            .and_then(|dev| dev.container.as_mut())
                                            .and_then(|cont| {
                                                cont.layers
                                                    .iter_mut()
                                                    .find(|l| l.gain_node_id == Some(gid))
                                            })
                                        else {
                                            return true;
                                        };
                                        if layer.gain_norm == unity {
                                            return true;
                                        }
                                        layer.gain_norm = unity;
                                        if self.input.hovered() == Some(id) {
                                            self.handle_hover_enter(id);
                                        }
                                        actions.push(V2Action::SetDeviceParam {
                                            device_id: gid,
                                            param_id: 0,
                                            param_key: "gain_db".to_owned(),
                                            value: unity,
                                            phase: ControlPhase::End,
                                        });
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                    if id == device_dock::ID_DEV_ALL_PARAMS_BASE.child(card.device_id) {
                        if let Some(dev) =
                            self.vm.devices.iter_mut().find(|d| d.id == card.device_id)
                        {
                            dev.show_all_params = !dev.show_all_params;
                        }
                        return true;
                    }
                }
                for &(slot_pos, _) in &dock.chain_insert_slots {
                    if id == device_dock::ID_DEV_CHAIN_INSERT_BASE.child(slot_pos as u64) {
                        self.popover = if self.popover == ActivePopover::AddDeviceAtSlot(slot_pos) {
                            ActivePopover::None
                        } else {
                            ActivePopover::AddDeviceAtSlot(slot_pos)
                        };
                        return true;
                    }
                }
                // New `BottomTab::Clip` controls
                let Some(clip_ed) = &dock.clip_editor else {
                    return false;
                };
                let cid = clip_ed.clip_id;
                if id == device_dock::ID_CLIP_DOCK_WARP_MODE {
                    let cur = self.clip_dock.extras(cid).warp_mode;
                    let idx = CLIP_WARP_MODES
                        .iter()
                        .position(|&m| m == cur)
                        .map_or(0, |i| (i + 1) % CLIP_WARP_MODES.len());
                    let next = CLIP_WARP_MODES[idx].to_owned();
                    self.clip_dock.extras_mut(cid).warp_mode = next.clone();
                    if let Some(clip) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                        clip.stretch_mode = next.clone();
                    }
                    actions.push(V2Action::SetClipWarpMode {
                        clip_id: cid,
                        mode: next,
                    });
                    return true;
                }
                for (idx, &(ratio, _)) in clip_ed.warp_ratio_chips.iter().enumerate() {
                    if id == device_dock::ID_CLIP_DOCK_WARP_RATIO_CHIP_BASE.child(idx as u64) {
                        self.clip_dock.extras_mut(cid).stretch_ratio = ratio;
                        actions.push(V2Action::SetClipWarpRatio {
                            clip_id: cid,
                            ratio,
                            phase: ControlPhase::End,
                        });
                        return true;
                    }
                }
                for (idx, &(take_id, _)) in clip_ed.comp_lane_chips.iter().enumerate() {
                    if id == device_dock::ID_CLIP_DOCK_COMP_LANE_BASE.child(take_id) {
                        actions.push(V2Action::AuditionTakeLane {
                            track_id: self.vm.selected_track_id,
                            lane_index: Some(idx),
                        });
                        return true;
                    }
                }
                if id == device_dock::ID_CLIP_DOCK_FOLLOW_ACTION {
                    let ex = self.clip_dock.extras_mut(cid);
                    ex.follow_action = ex.follow_action.cycle();
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_ENV_LINK {
                    let ex = self.clip_dock.extras_mut(cid);
                    ex.envelope_linked = !ex.envelope_linked;
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_MUTE {
                    if let Some(clip) = self
                        .vm
                        .selected_clip()
                        .filter(|clip| clip.id == cid && clip.kind == ClipKindVm::Audio)
                    {
                        actions.push(V2Action::SetAudioClipMuted {
                            clip_id: cid,
                            muted: !clip.muted,
                        });
                    }
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_PITCH_FINE && click_count >= 2 {
                    self.clip_dock.extras_mut(cid).fine_pitch_cents = 0;
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_STRETCH_RATIO && click_count >= 2 {
                    self.clip_dock.extras_mut(cid).stretch_ratio = 1.0;
                    actions.push(V2Action::SetClipWarpRatio {
                        clip_id: cid,
                        ratio: 1.0,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_LOOP_START {
                    if click_count >= 2 {
                        self.clip_dock.extras_mut(cid).loop_start_bars = 0.0;
                    } else {
                        let ex = self.clip_dock.extras_mut(cid);
                        ex.loop_start_bars = (ex.loop_start_bars + 0.5) % 4.0;
                    }
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_LOOP_LEN {
                    if let Some(clip) = self.vm.clips.iter_mut().find(|c| c.id == cid) {
                        clip.loop_bars = if click_count >= 2 {
                            4.0
                        } else if clip.loop_bars >= 8.0 {
                            1.0
                        } else {
                            clip.loop_bars + 1.0
                        };
                    }
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_PREVIEW_STRIP {
                    if let (Some(clip), Some(pos)) = (
                        self.vm.clips.iter().find(|c| c.id == cid),
                        self.last_press_pos,
                    ) {
                        let pr = clip_ed.preview_rect;
                        let frac = ((pos.x - pr.x) / pr.width.max(1.0)).clamp(0.0, 1.0) as f64;
                        let tick = (clip.start_tick + frac * clip.length_ticks.max(1.0))
                            .round()
                            .max(0.0);
                        self.vm.playhead_tick = tick;
                        actions.push(V2Action::SetPlayheadTick(tick));
                    }
                    return true;
                }
                false
            }
            UiEvent::DragStart {
                id, origin: pos, ..
            } => {
                if let Some(gl) = &dock.modular_graph {
                    for p in &gl.ports {
                        if id == p.widget_id && p.is_output {
                            self.graph_interaction.connecting =
                                Some(crate::modular_graph::PendingGraphWire {
                                    owner_device_id: gl.owner_device_id,
                                    from_node: p.node_id,
                                    from_port: p.port_key.clone(),
                                    from_pos: p.center,
                                    domain: p.domain,
                                    cursor_pos: pos,
                                });
                            return true;
                        }
                    }
                    for n in &gl.nodes {
                        if id == crate::modular_graph::ID_GRAPH_NODE_BASE.child(n.node_id) {
                            self.graph_interaction.dragging_node =
                                Some(crate::modular_graph::DraggingGraphNode {
                                    owner_device_id: gl.owner_device_id,
                                    node_id: n.node_id,
                                    start_world: Point::new(n.world_x, n.world_y),
                                    start_pointer: pos,
                                    current_world: Point::new(n.world_x, n.world_y),
                                });
                            actions.push(V2Action::MoveGraphNode {
                                owner_id: gl.owner_device_id,
                                node_id: n.node_id,
                                x: n.world_x,
                                y: n.world_y,
                                phase: ControlPhase::Begin,
                            });
                            return true;
                        }
                    }
                }
                if let Some(clip_ed) = &dock.clip_editor {
                    if id == device_dock::ID_CLIP_DOCK_PREVIEW_STRIP {
                        let cid = clip_ed.clip_id;
                        if let Some(clip) = self.vm.clips.iter().find(|c| c.id == cid) {
                            let pr = clip_ed.preview_rect;
                            let frac = ((pos.x - pr.x) / pr.width.max(1.0)).clamp(0.0, 1.0) as f64;
                            let tick = (clip.start_tick + frac * clip.length_ticks.max(1.0))
                                .round()
                                .max(0.0);
                            self.vm.playhead_tick = tick;
                            actions.push(V2Action::SetPlayheadTick(tick));
                            self.dock_drag =
                                Some(DockInteractiveDrag::ClipPreviewPlayhead { start_tick: tick });
                            return true;
                        }
                    }
                }
                for slot in &self.mod_dock.slots {
                    if id == device_dock::ID_MOD_DEPTH_BASE.child(slot.slot_id) {
                        let start_depth = slot.targets.first().map_or(0.25, |t| t.depth);
                        self.dock_drag = Some(DockInteractiveDrag::ModSlotDepth {
                            slot_id: slot.slot_id,
                            start_depth,
                        });
                        return true;
                    }
                }
                if let Some((_src_dev, slot_id)) = self.mod_dock.mapping_slot {
                    for card in &dock.cards {
                        for &(param_id, _kr) in &card.knob_rects {
                            if device_dock::ID_DEV_PARAM_BASE.child(param_id) == id {
                                let (pkey, plbl, start_depth) = self
                                    .vm
                                    .devices
                                    .iter()
                                    .find(|d| d.id == card.device_id)
                                    .and_then(|d| d.params.iter().find(|dp| dp.id == param_id))
                                    .map_or_else(
                                        || {
                                            (
                                                format!("param.{param_id}"),
                                                format!("Param {param_id}"),
                                                0.0,
                                            )
                                        },
                                        |dp| {
                                            (
                                                dp.key.clone(),
                                                dp.label.clone(),
                                                dp.mod_range.unwrap_or(0.0),
                                            )
                                        },
                                    );
                                self.dock_drag = Some(DockInteractiveDrag::ModMapTargetDepth {
                                    slot_id,
                                    device_id: card.device_id,
                                    param_id,
                                    param_key: pkey,
                                    param_label: plbl,
                                    start_depth,
                                });
                                return true;
                            }
                        }
                    }
                }
                let Some(clip_ed) = &dock.clip_editor else {
                    return false;
                };
                let cid = clip_ed.clip_id;
                if id == device_dock::ID_CLIP_DOCK_STRETCH_RATIO {
                    self.dock_drag = Some(DockInteractiveDrag::ClipStretchRatio {
                        clip_id: cid,
                        start_ratio: self.clip_dock.extras(cid).stretch_ratio,
                    });
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_PITCH_FINE {
                    self.dock_drag = Some(DockInteractiveDrag::ClipFinePitch {
                        clip_id: cid,
                        start_cents: self.clip_dock.extras(cid).fine_pitch_cents,
                    });
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_LOOP_START {
                    self.dock_drag = Some(DockInteractiveDrag::ClipLoopStart {
                        clip_id: cid,
                        start_bars: self.clip_dock.extras(cid).loop_start_bars,
                    });
                    return true;
                }
                if id == device_dock::ID_CLIP_DOCK_LOOP_LEN {
                    let start_bars = self
                        .vm
                        .clips
                        .iter()
                        .find(|c| c.id == cid)
                        .map_or(4.0, |c| c.loop_bars);
                    self.dock_drag = Some(DockInteractiveDrag::ClipLoopLen {
                        clip_id: cid,
                        start_bars,
                    });
                    return true;
                }
                false
            }
            UiEvent::DragMove { pos, total, .. } => {
                if let Some(pending) = self.graph_interaction.connecting.as_mut() {
                    pending.cursor_pos = pos;
                    return true;
                }
                if let Some(drag_n) = self.graph_interaction.dragging_node.as_mut() {
                    let scale = dock
                        .modular_graph
                        .as_ref()
                        .map_or(1.0, |g| g.scale.max(0.25));
                    let nx = drag_n.start_world.x + (pos.x - drag_n.start_pointer.x) / scale;
                    let ny = drag_n.start_world.y + (pos.y - drag_n.start_pointer.y) / scale;
                    drag_n.current_world = Point::new(nx, ny);
                    actions.push(V2Action::MoveGraphNode {
                        owner_id: drag_n.owner_device_id,
                        node_id: drag_n.node_id,
                        x: nx,
                        y: ny,
                        phase: ControlPhase::Update,
                    });
                    return true;
                }
                let Some(drag) = self.dock_drag.clone() else {
                    return false;
                };
                match drag {
                    DockInteractiveDrag::ClipStretchRatio {
                        clip_id,
                        start_ratio,
                    } => {
                        let next_ratio = (start_ratio + (-total.y * 0.005)).clamp(0.25, 4.0);
                        self.clip_dock.extras_mut(clip_id).stretch_ratio = next_ratio;
                        actions.push(V2Action::SetClipWarpRatio {
                            clip_id,
                            ratio: next_ratio,
                            phase: ControlPhase::Update,
                        });
                    }
                    DockInteractiveDrag::ClipFinePitch {
                        clip_id,
                        start_cents,
                    } => {
                        self.clip_dock.extras_mut(clip_id).fine_pitch_cents =
                            (start_cents as f32 - total.y * 0.6)
                                .round()
                                .clamp(-50.0, 50.0) as i32;
                    }
                    DockInteractiveDrag::ClipLoopStart {
                        clip_id,
                        start_bars,
                    } => {
                        self.clip_dock.extras_mut(clip_id).loop_start_bars =
                            (start_bars + total.x * 0.015).clamp(0.0, 16.0);
                    }
                    DockInteractiveDrag::ClipLoopLen {
                        clip_id,
                        start_bars,
                    } => {
                        if let Some(clip) = self.vm.clips.iter_mut().find(|c| c.id == clip_id) {
                            clip.loop_bars = (start_bars + total.x * 0.02).clamp(0.25, 64.0);
                        }
                    }
                    DockInteractiveDrag::ClipPreviewPlayhead { .. } => {
                        if let Some(clip_ed) = &dock.clip_editor {
                            if let Some(clip) =
                                self.vm.clips.iter().find(|c| c.id == clip_ed.clip_id)
                            {
                                let pr = clip_ed.preview_rect;
                                let frac =
                                    ((pos.x - pr.x) / pr.width.max(1.0)).clamp(0.0, 1.0) as f64;
                                let tick = (clip.start_tick + frac * clip.length_ticks.max(1.0))
                                    .round()
                                    .max(0.0);
                                self.vm.playhead_tick = tick;
                                actions.push(V2Action::SetPlayheadTick(tick));
                            }
                        }
                    }
                    DockInteractiveDrag::ModSlotDepth {
                        slot_id,
                        start_depth,
                    } => {
                        let next_depth = (start_depth - total.y * 0.006).clamp(-1.0, 1.0);
                        if let Some(slot) = self
                            .mod_dock
                            .slots
                            .iter_mut()
                            .find(|s| s.slot_id == slot_id)
                        {
                            if let Some(t) = slot.targets.first_mut() {
                                t.depth = next_depth;
                                if let Some(dev) =
                                    self.vm.devices.iter_mut().find(|d| d.id == t.device_id)
                                {
                                    if let Some(p) =
                                        dev.params.iter_mut().find(|dp| dp.id == t.param_id)
                                    {
                                        p.mod_range = Some(next_depth);
                                    }
                                }
                            }
                        }
                    }
                    DockInteractiveDrag::ModMapTargetDepth {
                        slot_id,
                        device_id,
                        param_id,
                        param_key,
                        param_label,
                        start_depth,
                    } => {
                        let next_depth = (start_depth - total.y * 0.006).clamp(-1.0, 1.0);
                        self.mod_dock.assign_target(
                            slot_id,
                            device_id,
                            param_id,
                            param_key,
                            param_label,
                            next_depth,
                        );
                        if let Some(dev) = self.vm.devices.iter_mut().find(|d| d.id == device_id) {
                            if let Some(p) = dev.params.iter_mut().find(|dp| dp.id == param_id) {
                                p.mod_range = Some(next_depth);
                            }
                        }
                    }
                }
                true
            }
            UiEvent::DragEnd { pos, .. } => {
                if let Some(pending) = self.graph_interaction.connecting.take() {
                    if let Some(gl) = &dock.modular_graph {
                        if let Some(target) = gl
                            .ports
                            .iter()
                            .filter(|p| !p.is_output && p.node_id != pending.from_node)
                            .find(|p| p.hit_rect.inflate(8.0).contains(pos))
                        {
                            actions.push(V2Action::ConnectGraphPorts {
                                owner_id: pending.owner_device_id,
                                from_node: pending.from_node,
                                from_port: pending.from_port,
                                to_node: target.node_id,
                                to_port: target.port_key.clone(),
                                amount: 1.0,
                            });
                        }
                    }
                    return true;
                }
                if let Some(drag_n) = self.graph_interaction.dragging_node.take() {
                    actions.push(V2Action::MoveGraphNode {
                        owner_id: drag_n.owner_device_id,
                        node_id: drag_n.node_id,
                        x: drag_n.current_world.x,
                        y: drag_n.current_world.y,
                        phase: ControlPhase::End,
                    });
                    return true;
                }
                if let Some(drag) = self.dock_drag.take() {
                    if let DockInteractiveDrag::ClipStretchRatio { clip_id, .. } = drag {
                        let ratio = self.clip_dock.extras(clip_id).stretch_ratio;
                        actions.push(V2Action::SetClipWarpRatio {
                            clip_id,
                            ratio,
                            phase: ControlPhase::End,
                        });
                    }
                    return true;
                }
                false
            }
            UiEvent::Cancel(_) => {
                if self.cancel_graph_interaction(actions) {
                    return true;
                }
                if self.dock_drag.is_some() {
                    self.dock_drag = None;
                    return true;
                }
                false
            }
            _ => false,
        }
    }
}

fn register_splitter_hits(r: &ShellRegions, hits: &mut HitStack) {
    if let Some(sr) = r.split_left {
        hits.add(
            HitRegion::new(ID_SPLIT_LEFT, sr, Sense::CLICK | Sense::DRAG | Sense::HOVER)
                .layer(ZLayer::Base)
                .cursor(CursorIcon::ResizeEw),
        );
    }
    if let Some(sr) = r.split_right {
        hits.add(
            HitRegion::new(
                ID_SPLIT_RIGHT,
                sr,
                Sense::CLICK | Sense::DRAG | Sense::HOVER,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeEw),
        );
    }
    if let Some(sr) = r.split_bottom {
        hits.add(
            HitRegion::new(
                ID_SPLIT_BOTTOM,
                sr,
                Sense::CLICK | Sense::DRAG | Sense::HOVER,
            )
            .layer(ZLayer::Base)
            .cursor(CursorIcon::ResizeNs),
        );
    }
}

fn paint_splitters(
    r: &ShellRegions,
    ws: &Workspace,
    input: &InputState,
    pal: &Palette,
    cmds: &mut Vec<Command>,
) {
    let show_grips = ws.layout_edit_mode || input.mods.alt;
    if let Some(sr) = r.split_left {
        draw_splitter(
            sr,
            Orientation::Vertical,
            input.hovered() == Some(ID_SPLIT_LEFT),
            input.is_dragging(ID_SPLIT_LEFT),
            show_grips,
            pal,
            cmds,
        );
    }
    if let Some(sr) = r.split_right {
        draw_splitter(
            sr,
            Orientation::Vertical,
            input.hovered() == Some(ID_SPLIT_RIGHT),
            input.is_dragging(ID_SPLIT_RIGHT),
            show_grips,
            pal,
            cmds,
        );
    }
    if let Some(sr) = r.split_bottom {
        draw_splitter(
            sr,
            Orientation::Horizontal,
            input.hovered() == Some(ID_SPLIT_BOTTOM),
            input.is_dragging(ID_SPLIT_BOTTOM),
            show_grips,
            pal,
            cmds,
        );
    }
}

pub(crate) fn inspector_output_options(vm: &StudioViewModel) -> Vec<String> {
    let tid = vm.selected_track_id;
    let mut opts = vec![
        "Master".to_owned(),
        "输出 1–2".to_owned(),
        "无输出".to_owned(),
    ];
    for g in &vm.tracks {
        if g.kind == TrackKindVm::Group && g.id != tid && !opts.contains(&g.name) {
            opts.push(g.name.clone());
        }
    }
    opts
}

pub(crate) fn inspector_auto_targets(vm: &StudioViewModel) -> Vec<String> {
    let Some(tr) = vm.selected_track() else {
        return vec!["Volume".to_owned(), "Pan".to_owned()];
    };
    if tr.auto_targets.is_empty() {
        vec!["Volume".to_owned(), "Pan".to_owned()]
    } else {
        tr.auto_targets.clone()
    }
}

#[derive(Clone, Debug)]
struct CommandBarLayout {
    rect: Rect,
    close_btn: Rect,
    input_rect: Rect,
    send_btn: Rect,
    quick_actions: [Rect; 4],
    response_rect: Option<Rect>,
}

fn layout_command_bar(win: Rect, vm: &StudioViewModel, text: &mut TextEngine) -> CommandBarLayout {
    let has_resp = !vm.assistant_response.trim().is_empty();
    let w = 540.0_f32.min((win.width - 32.0).max(280.0));
    let pad = 14.0;
    let h = if has_resp {
        let wrap_w = (w - pad * 2.0 - 16.0).max(40.0);
        let shaped = text.shape_wrapped(&vm.assistant_response, &type_scale::BODY_12, wrap_w);
        let resp_h = (shaped.height + 16.0).max(56.0);
        let max_h = (win.height - TOPBAR_H - 36.0).max(160.0);
        (124.0 + resp_h).min(max_h)
    } else {
        142.0
    };
    let x = win.center().x - w * 0.5;
    let y = (TOPBAR_H + 20.0).min((win.bottom() - h - 16.0).max(16.0));
    let rect = Rect::new(x, y, w, h);
    let close_btn = Rect::new(rect.right() - pad - 20.0, rect.y + 10.0, 20.0, 20.0);
    let send_w = 64.0;
    let input_y = rect.y + 38.0;
    let input_rect = Rect::new(
        rect.x + pad,
        input_y,
        (rect.width - pad * 2.0 - send_w - 8.0).max(120.0),
        30.0,
    );
    let send_btn = Rect::new(input_rect.right() + 8.0, input_y, send_w, 30.0);

    let qa_y = input_rect.bottom() + 10.0;
    let qa_gap = 6.0;
    let qa_w = ((rect.width - pad * 2.0 - qa_gap * 3.0) / 4.0).max(48.0);
    let quick_actions = [
        Rect::new(rect.x + pad, qa_y, qa_w, 24.0),
        Rect::new(rect.x + pad + (qa_w + qa_gap), qa_y, qa_w, 24.0),
        Rect::new(rect.x + pad + (qa_w + qa_gap) * 2.0, qa_y, qa_w, 24.0),
        Rect::new(rect.x + pad + (qa_w + qa_gap) * 3.0, qa_y, qa_w, 24.0),
    ];

    let response_rect = has_resp.then(|| {
        let ry = qa_y + 32.0;
        Rect::new(
            rect.x + pad,
            ry,
            rect.width - pad * 2.0,
            (rect.bottom() - pad - ry).max(36.0),
        )
    });

    CommandBarLayout {
        rect,
        close_btn,
        input_rect,
        send_btn,
        quick_actions,
        response_rect,
    }
}

fn register_command_bar_hits(layout: &CommandBarLayout, hits: &mut HitStack) {
    hits.add(HitRegion::new(ID_COMMAND_BAR_BG, layout.rect, Sense::CLICK).layer(ZLayer::Popover));
    hits.add(
        HitRegion::new(ID_COMMAND_BAR_CLOSE, layout.close_btn, Sense::CLICK)
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
    );
    hits.add(
        HitRegion::new(
            ID_COMMAND_BAR_INPUT,
            layout.input_rect,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Popover)
        .cursor(CursorIcon::Text),
    );
    hits.add(
        HitRegion::new(
            ID_COMMAND_BAR_SEND,
            layout.send_btn,
            Sense::CLICK | Sense::FOCUS,
        )
        .layer(ZLayer::Popover)
        .cursor(CursorIcon::Pointer),
    );
    for (idx, &r) in layout.quick_actions.iter().enumerate() {
        hits.add(
            HitRegion::new(
                ID_COMMAND_BAR_ACTION_BASE.child(idx as u64),
                r,
                Sense::CLICK | Sense::HOVER,
            )
            .layer(ZLayer::Popover)
            .cursor(CursorIcon::Pointer),
        );
    }
}

fn paint_command_bar(
    ctx: &mut PaintCtx<'_>,
    layout: &CommandBarLayout,
    vm: &StudioViewModel,
    input: &InputState,
    opaque_over_glass: bool,
) {
    let pal = ctx.palette;
    let opts = FloatGlassOptions {
        radius: radius::FLOAT,
        opaque_over_glass,
        reduce_transparency: ctx.reduce_transparency,
        ..FloatGlassOptions::default()
    };
    draw_float_glass(layout.rect, opts, pal, ctx.craft, ctx.cmds);

    let pad = 14.0;
    ctx.text.draw_label(
        "AI 助手 · 本地分析 · 模型未连接",
        &type_scale::LABEL_13,
        Rect::new(layout.rect.x + pad, layout.rect.y + 10.0, 220.0, 20.0),
        TextAlign::Start,
        pal.ink,
        ctx.cmds,
    );
    ctx.text.draw_label(
        "Ctrl+K / F1 · Esc 关闭",
        &type_scale::CAPTION_10,
        Rect::new(
            layout.close_btn.x - 148.0,
            layout.rect.y + 10.0,
            140.0,
            20.0,
        ),
        TextAlign::End,
        pal.muted,
        ctx.cmds,
    );
    let close_hov = input.hovered() == Some(ID_COMMAND_BAR_CLOSE);
    draw_icon(
        Icon::Close,
        layout.close_btn.inflate(-4.0),
        if close_hov { pal.ink } else { pal.muted },
        ctx.cmds,
    );

    draw_well(
        layout.input_rect,
        radius::CONTROL,
        Some(pal.well),
        pal,
        ctx.cmds,
    );
    let input_focused = input.focus() == Some(ID_COMMAND_BAR_INPUT);
    if input_focused {
        ctx.cmds.push(Command::Outline {
            rect: layout.input_rect,
            radius: radius::CONTROL,
            width: 1.5,
            color: pal.select,
        });
    }
    let prompt_empty = vm.assistant_prompt.is_empty();
    let prompt_display = if prompt_empty {
        "输入工程、和弦、混音或延迟，按回车分析"
    } else {
        vm.assistant_prompt.as_str()
    };
    ctx.text.draw_label(
        prompt_display,
        &type_scale::BODY_12,
        layout.input_rect.inflate_xy(-10.0, 0.0),
        TextAlign::Start,
        if prompt_empty { pal.muted } else { pal.ink },
        ctx.cmds,
    );
    draw_pill_button(
        ctx,
        layout.send_btn,
        Some("执行"),
        None,
        PillVariant::Primary,
        WidgetState::from_input(ID_COMMAND_BAR_SEND, input),
    );

    for (idx, &lbl) in sidebar::QUICK_PROMPTS.iter().enumerate() {
        draw_pill_button(
            ctx,
            layout.quick_actions[idx],
            Some(lbl),
            None,
            PillVariant::Neutral,
            WidgetState::from_input(ID_COMMAND_BAR_ACTION_BASE.child(idx as u64), input),
        );
    }

    if let Some(rr) = layout.response_rect {
        draw_well(rr, radius::CONTROL, Some(pal.well), pal, ctx.cmds);
        ctx.cmds.push(Command::PushClip(rr));
        let shaped = ctx.text.shape_wrapped(
            &vm.assistant_response,
            &type_scale::BODY_12,
            (rr.width - 16.0).max(40.0),
        );
        ctx.text.draw(
            &shaped,
            Point::new(rr.x + 8.0, rr.y + 8.0),
            pal.ink,
            ctx.cmds,
        );
        ctx.cmds.push(Command::PopClip);
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;

#[cfg(test)]
mod w1_2_tests {
    use super::*;

    #[test]
    fn frame_physical_collects_all_overlay_occluders_and_clamps_peek_inside_center() {
        for (w, h, scale) in [(1440_u32, 900_u32, 1.5_f32), (1280, 720, 1.0)] {
            let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
            wb.workspace.reduced_motion = true;
            wb.set_view_mode(ViewMode::Arrange);
            wb.open_context_peek();
            let out = wb.frame(w, h, scale, 1.0 / 60.0, &[]);

            let win = Rect::new(0.0, 0.0, w as f32, h as f32);
            let regions = compute_shell_regions(&mut wb.layout_tree, win, &wb.workspace);
            let peek_rect = wb
                .overlays
                .iter()
                .find(|e| e.layer == ZLayer::FloatPeek)
                .expect("context peek overlay")
                .rect;
            assert!(
                out.frame.overlay_occluders.contains(&peek_rect),
                "peek rect must be in FrameScene::overlay_occluders"
            );
            assert!(
                peek_rect.x >= regions.center.x + 12.0 - 0.01
                    && peek_rect.right() <= regions.center.right() - 12.0 + 0.01
                    && peek_rect.y >= regions.center.y + 12.0 - 0.01
                    && peek_rect.bottom() <= regions.center.bottom() - 12.0 + 0.01,
                "Clip peek {peek_rect:?} escaped center {:?} at {w}x{h}@{scale}x",
                regions.center
            );
            if let Some(right_r) = regions.right {
                assert!(peek_rect.intersect(right_r).is_empty());
            }
            if let Some(bottom_r) = regions.bottom {
                assert!(peek_rect.intersect(bottom_r).is_empty());
            }

            // Also verify Night Mix Device Peek (Ladder 24) occludes playhead and fits center at 1440x900
            if w == 1440 {
                wb.workspace.peeks.clear();
                wb.set_theme(ThemeId::Night);
                wb.set_view_mode(ViewMode::Mix);
                wb.open_context_peek();
                wb.popover = ActivePopover::FileMenu;
                wb.vm.color_picker_open = true;
                wb.show_notice("测试提示", false);
                let out_all = wb.frame(w, h, scale, 1.0 / 60.0, &[]);
                assert_eq!(
                    out_all.frame.overlay_occluders.len(),
                    4,
                    "expected peek + color_picker + popover + toast in overlay_occluders: {:?}",
                    out_all.frame.overlay_occluders
                );
            }
        }
    }
}

#[cfg(test)]
mod w2_4_tests {
    use super::*;
    use crate::device_dock::ClipFollowAction;
    use purloom_ui_core::{BottomTab, Modifiers, PointerButton};

    fn click_at(pos: Point) -> [InputEvent; 2] {
        [
            InputEvent::PointerDown {
                pos,
                button: PointerButton::Primary,
                mods: Modifiers::default(),
                time: 0.1,
            },
            InputEvent::PointerUp {
                pos,
                button: PointerButton::Primary,
                time: 0.15,
            },
        ]
    }

    #[test]
    fn add_device_menu_two_columns_preserves_reverb_click_and_includes_mods_and_containers() {
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.lfo"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.follower"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.macro"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.random"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.fx-layer"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.instrument-layer"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.fx-selector"));
        assert!(ADD_DEVICE_MENU_ITEMS
            .iter()
            .any(|&(_, k)| k == "purloom.note-fx"));

        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.workspace.reduced_motion = true;
        wb.set_view_mode(ViewMode::Arrange);
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        let regions = compute_shell_regions(
            &mut wb.layout_tree,
            Rect::new(0.0, 0.0, 1440.0, 900.0),
            &wb.workspace,
        );
        let insp_l = inspector::layout_inspector_for(regions.left.unwrap(), &wb.vm, &wb.workspace);
        let out_open = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &click_at(insp_l.add_device.center()),
        );
        assert!(out_open.actions.is_empty());
        assert_eq!(wb.popover, ActivePopover::AddDeviceMenu);

        let rev_idx = ADD_DEVICE_MENU_ITEMS
            .iter()
            .position(|&(_, k)| k == "purloom.reverb")
            .unwrap();
        let rev_pt = Point::new(
            insp_l.add_device.right() + 40.0,
            insp_l.add_device.y + 6.0 + rev_idx as f32 * 26.0 + 13.0,
        );
        let out_add = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(rev_pt));
        assert!(matches!(
            out_add.actions.last(),
            Some(V2Action::AddDevice { kind, .. }) if kind == "purloom.reverb"
        ));
    }

    #[test]
    fn modulator_strip_expand_add_map_mode_cursor_occluder_and_target_assignment() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.workspace.reduced_motion = true;
        wb.set_view_mode(ViewMode::Arrange);
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = BottomTab::Devices;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        let dev_id = wb
            .vm
            .devices
            .first()
            .expect("selected track showcase device")
            .id;
        let toggle_r = wb
            .hits
            .get(device_dock::ID_DEV_MOD_TOGGLE_BASE.child(dev_id))
            .expect("mod toggle hit")
            .rect;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(toggle_r.center()));
        assert!(wb.mod_dock.is_expanded(dev_id));

        let add_r = wb
            .hits
            .get(device_dock::ID_MOD_ADD_BTN_BASE.child(dev_id))
            .expect("mod add btn")
            .rect;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(add_r.center()));
        assert_eq!(wb.popover, ActivePopover::AddModulatorMenu(dev_id));

        let lfo_r = wb
            .hits
            .get(ID_MENU_ITEM_BASE.child(0))
            .expect("lfo menu item")
            .rect;
        let before_slots = wb.mod_dock.slots.len();
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(lfo_r.center()));
        assert_eq!(wb.mod_dock.slots.len(), before_slots + 1);
        let new_slot_id = wb.mod_dock.slots.last().unwrap().slot_id;

        let map_r = wb
            .hits
            .get(device_dock::ID_MOD_MAP_BTN_BASE.child(new_slot_id))
            .expect("map button")
            .rect;
        let out_map = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(map_r.center()));
        assert_eq!(wb.mod_dock.mapping_slot, Some((dev_id, new_slot_id)));
        assert_eq!(out_map.cursor, CursorIcon::Crosshair);
        assert!(
            wb.overlays.iter().any(|e| e.id == OVL_MOD_MAP_BANNER),
            "Modulate-Map banner must register in OverlayStack"
        );
        let banner_rect = wb
            .overlays
            .iter()
            .find(|e| e.id == OVL_MOD_MAP_BANNER)
            .unwrap()
            .rect;
        assert!(out_map.frame.overlay_occluders.contains(&banner_rect));

        // Assign a target parameter on another device (or any device param hit)
        let target_param = wb
            .vm
            .devices
            .iter()
            .rev()
            .flat_map(|d| d.params.iter())
            .find(|p| {
                wb.hits
                    .get(device_dock::ID_DEV_PARAM_BASE.child(p.id))
                    .is_some_and(|r| r.sense.contains(purloom_ui_core::Sense::CLICK))
            })
            .expect("param hit")
            .id;
        let param_r = wb
            .hits
            .get(device_dock::ID_DEV_PARAM_BASE.child(target_param))
            .unwrap()
            .rect;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(param_r.center()));
        let slot = wb
            .mod_dock
            .slots
            .iter()
            .find(|s| s.slot_id == new_slot_id)
            .unwrap();
        assert!(slot.targets.iter().any(|t| t.param_id == target_param));

        let done_r = wb.hits.get(ID_MOD_MAP_DONE).expect("done button").rect;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(done_r.center()));
        assert_eq!(wb.mod_dock.mapping_slot, None);
    }

    #[test]
    fn clip_tab_warp_follow_env_link_and_mute_controls_update_state() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let audio = vm
            .clips
            .iter()
            .find(|c| c.kind == crate::snapshot::ClipKindVm::Audio)
            .unwrap();
        vm.selected_clip_id = audio.id;
        vm.selected_clip_ids = vec![audio.id];
        vm.selected_track_id = audio.track_id;
        let mut wb = V2Workbench::bundled_for_tests(vm);
        wb.workspace.reduced_motion = true;
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = BottomTab::Clip;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        let cid = wb.vm.selected_clip_id;
        let warp_r = wb
            .hits
            .get(device_dock::ID_CLIP_DOCK_WARP_MODE)
            .expect("warp button")
            .rect;
        let before_warp = wb.clip_dock.extras(cid).warp_mode;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(warp_r.center()));
        assert_ne!(wb.clip_dock.extras(cid).warp_mode, before_warp);

        let follow_r = wb
            .hits
            .get(device_dock::ID_CLIP_DOCK_FOLLOW_ACTION)
            .expect("follow action")
            .rect;
        assert_eq!(
            wb.clip_dock.extras(cid).follow_action,
            ClipFollowAction::None
        );
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(follow_r.center()));
        assert_eq!(
            wb.clip_dock.extras(cid).follow_action,
            ClipFollowAction::Next
        );

        let link_r = wb
            .hits
            .get(device_dock::ID_CLIP_DOCK_ENV_LINK)
            .expect("env link")
            .rect;
        let before_link = wb.clip_dock.extras(cid).envelope_linked;
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &click_at(link_r.center()));
        assert_eq!(wb.clip_dock.extras(cid).envelope_linked, !before_link);
    }

    #[test]
    fn clip_dock_mute_waits_for_document_projection_and_rejects_fallback_clips() {
        let mut vm = crate::snapshot::test_fixture_vm();
        let index = vm
            .clips
            .iter()
            .position(|clip| clip.kind == crate::snapshot::ClipKindVm::Audio)
            .unwrap();
        let audio = vm.clips.remove(index);
        let cid = audio.id;
        assert!(!audio.muted);
        vm.selected_clip_id = cid;
        vm.selected_clip_ids = vec![cid];
        vm.selected_track_id = audio.track_id;
        vm.clips.insert(0, audio);
        let mut wb = V2Workbench::bundled_for_tests(vm);
        wb.workspace.reduced_motion = true;
        wb.workspace.bottom_open = true;
        wb.workspace.bottom_tab = BottomTab::Clip;
        wb.frame(960, 600, 1., 0.016, &[]);
        let mute = wb.hits.get(device_dock::ID_CLIP_DOCK_MUTE).unwrap().rect;
        assert!(mute.width >= 56.0);
        assert_eq!(
            wb.hits
                .hit(mute.center(), purloom_ui_core::Sense::CLICK)
                .unwrap()
                .id,
            device_dock::ID_CLIP_DOCK_MUTE
        );

        let click = wb.frame(960, 600, 1., 0.016, &click_at(mute.center()));
        assert!(!wb.vm.selected_clip().unwrap().muted);
        assert_eq!(
            click.actions,
            [V2Action::SetAudioClipMuted {
                clip_id: cid,
                muted: true
            }]
        );
        wb.frame(960, 600, 1., 0.016, &[]);
        assert!(!wb.vm.selected_clip().unwrap().muted);

        wb.vm.selected_clip_id = u64::MAX;
        wb.vm.selected_clip_ids.clear();
        wb.frame(960, 600, 1., 0.016, &[]);
        assert!(wb.hits.get(device_dock::ID_CLIP_DOCK_MUTE).is_none());

        let note = wb
            .vm
            .clips
            .iter()
            .find(|clip| clip.kind == crate::snapshot::ClipKindVm::Midi)
            .unwrap();
        wb.vm.selected_clip_id = note.id;
        wb.vm.selected_track_id = note.track_id;
        wb.frame(960, 600, 1., 0.016, &[]);
        assert!(wb.hits.get(device_dock::ID_CLIP_DOCK_MUTE).is_none());
    }

    #[test]
    fn launcher_dock_slot_aligns_one_to_one_and_clap_banner_and_dialog_preserve_occluders() {
        let mut wb = V2Workbench::bundled_for_tests(crate::snapshot::test_fixture_vm());
        wb.workspace.reduced_motion = true;
        wb.set_view_mode(ViewMode::Arrange);
        wb.set_launcher_open(true);
        wb.show_clap_crash_banner("Surge XT", 42, "worker IPC timeout");
        let _ = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);

        let win = Rect::new(0.0, 0.0, 1440.0, 900.0);
        let regions = compute_shell_regions_for(
            &mut wb.layout_tree,
            win,
            &wb.workspace,
            true,
            wb.launcher_width,
            true,
            false,
        );
        let lr = regions.launcher.expect("launcher region");
        let br = regions.clap_banner.expect("clap banner region");
        assert!(br.bottom() <= regions.center.y + 0.01);
        assert!(lr.right() <= regions.center.x + 0.01);

        let arr_l = arranger::layout_arranger(regions.center, &wb.vm);
        let ll = crate::launcher::layout_launcher(lr, &wb.vm, &wb.vm.launcher);
        let track_rows: Vec<_> = arr_l.rows.iter().filter(|r| !r.is_auto_lane).collect();
        let launcher_track_rows: Vec<_> = ll.rows.iter().filter(|r| !r.is_auto_lane).collect();
        assert_eq!(launcher_track_rows.len(), track_rows.len());
        for (lrow, arow) in launcher_track_rows.iter().zip(track_rows.iter()) {
            assert_eq!(lrow.track_id, arow.track_id);
            assert!((lrow.row_rect.y - arow.header.y).abs() < 0.01);
            assert!((lrow.row_rect.height - arow.header.height).abs() < 0.01);
        }

        // Open non-blurred Preferences dialog and verify Modal floor + overlay_occluders
        wb.open_preferences(0);
        let out_dlg = wb.frame(1440, 900, 1.0, 1.0 / 60.0, &[]);
        assert_eq!(wb.overlays.modal_floor(), Some(ZLayer::Modal));
        let dlg_rect = wb
            .overlays
            .iter()
            .find(|e| e.id == OVL_MODAL_DIALOG)
            .unwrap()
            .rect;
        assert!(out_dlg.frame.overlay_occluders.contains(&dlg_rect));

        // Esc closes modal dialog cleanly
        let _ = wb.frame(
            1440,
            900,
            1.0,
            1.0 / 60.0,
            &[InputEvent::Key {
                key: Key::Escape,
                mods: Modifiers::default(),
            }],
        );
        assert_eq!(wb.active_dialog, None);
    }
}
