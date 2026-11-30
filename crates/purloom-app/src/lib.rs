mod audio;
mod chain_state;
mod compile;
mod content;
mod demo;
mod device_params;
mod editor;
mod export;
mod export_job;
pub mod extensions;
mod ime_sync;
pub mod lifecycle;
mod midi_inputs;
#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
mod midir_backend;
mod picture;
mod play;
mod playback;
pub mod preferences;
mod sample;
mod shell;
mod shell_events;
mod sketch;
mod snapshot;
mod starter;
pub mod studio;
mod timeline_map;
pub mod v2_app;
pub mod v2_sync;
mod wav;
mod waveforms;
mod window;
mod workbench;

#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub use audio::{backend_error, caps_from_ranges, event_for, CpalBackend};
pub use audio::{
    devices_command, driver_bits, enumerate_output_devices, format_listing, lend, open_stream,
    tick_position, write_listing, Backend, BackendError, BackendEvent, Built, Claim, CompileFn,
    DeviceListing, DeviceReport, DeviceSelector, EventSink, InputBackend, Lent, MidiRouting,
    NullAudioBackend, PositionFn, PreviewOutput, Running, RunningStream, SelectorError, Session,
    SessionCounters, SessionInputs, SessionState, SessionStatus, Snapshot, MAX_RENEGOTIATIONS,
    MAX_REOPENS, NOT_BUILT_MESSAGE, NO_DEVICES_MESSAGE, REOPEN_INTERVAL_NS,
};
pub use chain_state::{apply_chain_action, DeviceRackModel};
pub use compile::compile;
pub use content::{open_content, Content};
pub use demo::{write_demo, DemoError, DemoReport};
pub use editor::{
    key_actions, resolve, resolve_for, shortcut_path, ActionAvailability, ActionChord,
    ActionContext, ActionDescriptor, ActionHandlerKind, ActionId, ActionKey, ActionRegistry,
    ActionScope, ActionTrigger, AppAction, Applied, ArrangementTool, DisplacedDefault, Editor,
    MenuPath, MouseButton, RegistryError, Selection, ShortcutConfigError, TriggerConflict,
    TriggerParseError, ViewContext, WorkbenchAction,
};
pub use export::{export_command, parse_export_args, ExportArgs, EXPORT_USAGE};
pub use export_job::{ExportEnd, ExportJob, ExportProgress, ExportRequest, ExportSummary};
pub use ime_sync::{ImeCall, ImeSync};
pub use lifecycle::{NativeV2Dialogs, QueuedV2Dialogs, V2FileDialogs};
pub use midi_inputs::{
    MidiBackend, MidiConnection, MidiError, MidiInputs, PortInfo, SCAN_INTERVAL_NS,
};
#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub use midir_backend::MidirBackend;
pub use picture::paint;
pub use play::{
    format_status_line, parse_play_args, play_command, play_project, run_play, PlayArgs,
    PlayLimits, NOTHING_TO_PLAY, PLAY_USAGE,
};
pub use playback::{
    banner, compile_published, live_compile, stop_play_start, stored_value, BackendFactory,
    LaunchTiming, LauncherAction, LauncherSource, LauncherState, LiveConfig, LivePlayback,
    LiveStats, MidiFactory, PlaybackClock, PlaybackPort, PlaybackState, PlaybackStatus,
    PreviewPhase, Published, Reported, SourceFactory, Step, TimeMap, Wanted,
};
pub use sample::{
    sample_project_command, write_sample_project, SampleError, SampleReport, SAMPLE_PROJECT_USAGE,
};
pub use shell_events::{
    blit, cursor_icon, logical_size, pace, poll_instant, xrgb, KeyInput, Pacing, Translator,
};
pub use sketch::{demo_sketch, Layer, Sketch};
pub use snapshot::{
    render_device_chain, render_workbench, sample_chain, snapshot_command, write_ui_snapshot,
    SNAPSHOT_HEIGHT, SNAPSHOT_USAGE, SNAPSHOT_WIDTH,
};
pub use starter::build_starter_project;
pub use timeline_map::{content_ticks, meters_for_ui, source_frame_at};
pub use v2_app::{V2Controller, V2FrameStep, V2HeadlessApp};
pub use wav::encode_wav;
pub use waveforms::{AssetPeaks, PyramidRequest, PyramidState, PyramidWorker};
pub use window::{parse_window_args, window_command, WindowArgs, WINDOW_USAGE};
pub use workbench::{
    arrangement_view, asset_name, content_of, display_text, export_end, left_meter, open_workbench,
    track_color, window_title, Dialog, FrameOutput, ViewState, WaveSource, Workbench,
    WorkbenchError,
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-app");
    }
}
