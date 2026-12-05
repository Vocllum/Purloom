mod backend;
mod banks;
#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
mod cpal_backend;
mod diagnostics;
mod input;
mod listing;
mod negotiate;
mod null_backend;
mod panic_text;
mod recovery;
mod selector;
mod session;
mod stream;
mod telemetry;

pub use backend::{driver_bits, Backend, BackendError, BackendEvent, EventSink, RunningStream};
pub use banks::Built;
pub(crate) use banks::SyncFn;
#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub use cpal_backend::{backend_error, caps_from_ranges, event_for, CpalBackend};
pub use diagnostics::Reported;
pub(crate) use diagnostics::{lock, PlanDiagnostics};
pub use input::InputBackend;
pub(crate) use input::{real_input, recording_channels, Capture};
pub use listing::{
    devices_command, enumerate_output_devices, format_listing, write_listing, DeviceListing,
    DeviceReport, NOT_BUILT_MESSAGE, NO_DEVICES_MESSAGE,
};
pub use null_backend::NullAudioBackend;
pub use selector::{DeviceSelector, SelectorError};
pub use session::{
    tick_position, CompileFn, MidiRouting, PositionFn, PreviewOutput, Session, SessionCounters,
    SessionInputs, SessionState, SessionStatus, Snapshot, MAX_RENEGOTIATIONS, MAX_REOPENS,
    REOPEN_INTERVAL_NS,
};
pub(crate) use session::{TableConfig, TableFn, TableJob, TableKey, TableSwap};
pub use stream::{lend, open_stream, Claim, Lent, Running};
