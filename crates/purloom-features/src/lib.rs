//! Modular DAW feature views for Purloom Studio v2 (shell, arranger, inspector, browser,
//! device dock, mixer, piano roll, comping, floating peeks).

pub mod actions_menu;
pub mod arranger;
mod automation_curve;
pub mod comping;
pub mod device_dock;
pub mod dialogs_settings;
pub mod footer;
pub mod inspector;
pub mod launcher;
pub mod mixer;
pub mod modular_graph;
pub mod peek;
pub mod piano_roll;
pub mod selection_bar;
pub mod shell;
pub mod sidebar;
pub mod snapshot;
pub mod topbar;
mod track_identity;

pub use dialogs_settings::{
    BackdropPresetKind, ClapCrashBannerVm, ClapPluginEntryVm, ClapPluginStatusVm,
    CrashRecoveryPromptVm, SettingsDialogVm, SettingsModalState, SettingsTab, SettingsUiAction,
    ShortcutEntryVm, ThemeCardKind,
};
pub use launcher::{
    LauncherCellLayout, LauncherFollowActionKind, LauncherFollowActionVm, LauncherHit,
    LauncherLayout, LauncherOwnerVm, LauncherPanelVm, LauncherQuantizeVm, LauncherRowLayout,
    LauncherSceneHeaderLayout, LauncherSceneVm, LauncherSlotState, LauncherSlotVm,
    LauncherTrackStateVm,
};
pub use shell::{
    compute_shell_regions_default, compute_shell_regions_for_vm, is_bottom_dock_collapsed,
    ShellRegions, V2FrameOutput, V2Workbench, COLLAPSED_BOTTOM_DOCK_H,
};
pub use snapshot::{
    device_kind_from_id, group_browser_items_by_section, project_comp_takes_for_track,
    project_devices_for_track, project_notes_for_clip, project_sends_for_track,
    AudioEngineSummaryVm, AutoPointVm, BrowserCategory, BrowserItemVm, ChordVm, ClipKindVm, ClipVm,
    CompTakeVm, CompToolMode, CompZoomTab, ControlPhase, CrossfadeCurve, DeviceKindVm,
    DeviceParamVm, DevicePresetVm, DeviceTelemetryVm, DeviceVm, EditTool, ExprLaneKind,
    HistogramSummaryVm, HistogramTargetKind, MidiNoteVm, MultiSelectSummaryVm, SectionMarkerVm,
    SendVm, StudioViewModel, TrackKindVm, TrackVm, V2Action, ViewMode,
};
