use std::fmt;
use std::sync::Arc;

use purloom_engine::{Choice, DeviceCaps, DriverEvent, Pump};

use super::selector::DeviceSelector;

/// Called from driver threads, possibly several at once, so it must only record.
pub type EventSink = Arc<dyn Fn(BackendEvent) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendEvent {
    Lost,
    Rebuild,
    Rerouted,
    Xrun,
    RealtimeDenied,
    Other,
}

/// The engine bit a backend event sets in `Telemetry::report`; `RealtimeDenied` is a notice and has none.
pub fn driver_bits(event: BackendEvent) -> Option<u32> {
    match event {
        BackendEvent::Lost => Some(DriverEvent::LOST),
        BackendEvent::Rebuild => Some(DriverEvent::REBUILD),
        BackendEvent::Rerouted => Some(DriverEvent::REROUTED),
        BackendEvent::Xrun => Some(DriverEvent::XRUN),
        BackendEvent::RealtimeDenied => None,
        BackendEvent::Other => Some(DriverEvent::OTHER),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    DeviceMissing,
    HostUnavailable,
    UnsupportedConfig,
    Busy,
    Permission,
    Other(String),
}

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceMissing => f.write_str("no such output device"),
            Self::HostUnavailable => f.write_str("the audio system is not available"),
            Self::UnsupportedConfig => {
                f.write_str("the device does not support the requested configuration")
            }
            Self::Busy => f.write_str("the output device is busy"),
            Self::Permission => f.write_str("permission to use the output device was denied"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for BackendError {}

/// Dropping it stops the callback and releases the pump on the dropping thread.
pub trait RunningStream: Send {
    /// True when the driver has dropped the callback while this stream is still held.
    fn released(&self) -> bool;
}

pub trait Backend {
    fn probe(&mut self, selector: &DeviceSelector) -> Result<DeviceCaps, BackendError>;

    fn open(
        &mut self,
        selector: &DeviceSelector,
        choice: &Choice,
        pump: Pump,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError>;
}
