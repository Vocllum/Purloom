//! Modular DAW feature views for Purloom Studio v2 (shell, arranger, inspector, browser,
//! device dock, mixer, piano roll, comping, floating peeks).

pub mod arranger;
pub mod comping;
pub mod device_dock;
pub mod footer;
pub mod inspector;
pub mod mixer;
pub mod peek;
pub mod piano_roll;
pub mod shell;
pub mod sidebar;
pub mod snapshot;
pub mod topbar;

pub use shell::{V2FrameOutput, V2Workbench};
pub use snapshot::{
    project_comp_takes_for_track, project_devices_for_track, project_notes_for_clip,
    project_sends_for_track, AutoPointVm, BrowserCategory, BrowserItemVm, ChordVm, ClipKindVm,
    ClipVm, CompTakeVm, ControlPhase, CrossfadeCurve, DeviceKindVm, DeviceParamVm, DeviceVm,
    EditTool, ExprLaneKind, MidiNoteVm, SectionMarkerVm, SendVm, StudioViewModel, TrackKindVm,
    TrackVm, V2Action, ViewMode,
};
