use std::fmt;
use std::sync::Arc;

use purloom_engine::{Choice, DeviceCaps, Pump};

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
