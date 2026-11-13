mod audio;
mod chain_state;
mod compile;
mod demo;
mod export;
mod picture;
mod sample;
#[cfg(windows)]
mod shell;
mod sketch;
mod snapshot;
mod wav;

#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub use audio::{backend_error, caps_from_ranges, event_for, CpalBackend};
pub use audio::{
    devices_command, enumerate_output_devices, format_listing, lend, open_stream, write_listing,
    Backend, BackendError, BackendEvent, Claim, DeviceListing, DeviceReport, DeviceSelector,
    EventSink, Lent, Running, RunningStream, SelectorError, NOT_BUILT_MESSAGE, NO_DEVICES_MESSAGE,
};
pub use chain_state::apply_chain_action;
pub use compile::compile;
pub use demo::{write_demo, DemoError, DemoReport};
pub use export::{export_command, parse_export_args, ExportArgs, EXPORT_USAGE};
pub use picture::paint;
pub use sample::{
    sample_project_command, write_sample_project, SampleError, SampleReport, SAMPLE_PROJECT_USAGE,
};
#[cfg(windows)]
pub use shell::{run_window, ShellError};
pub use sketch::{demo_sketch, Layer, Sketch};
pub use snapshot::{
    render_device_chain, sample_chain, write_ui_snapshot, SNAPSHOT_HEIGHT, SNAPSHOT_WIDTH,
};
pub use wav::encode_wav;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-app");
    }
}
