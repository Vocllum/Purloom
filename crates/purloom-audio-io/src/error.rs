use std::fmt;
use std::io;

use purloom_core::{MAX_CHANNELS, MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Malformed(&'static str),
    UnsupportedFormat {
        format_tag: u16,
        bits_per_sample: u16,
    },
    UnsupportedSampleRate {
        sample_rate: u32,
    },
    UnsupportedChannelCount {
        channels: u16,
    },
    Truncated,
    TooLarge,
    FrameCount {
        declared: u64,
        actual: u64,
    },
    PartialFrame {
        samples: usize,
        channels: u16,
    },
    BufferTooSmall {
        samples: usize,
        channels: u16,
    },
    Resample(String),
    Project(purloom_core::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Malformed(reason) => write!(formatter, "malformed WAV file: {reason}"),
            Self::UnsupportedFormat {
                format_tag,
                bits_per_sample,
            } => write!(
                formatter,
                "unsupported WAV encoding: format tag {format_tag:#06x}, {bits_per_sample} bits per sample"
            ),
            Self::UnsupportedSampleRate { sample_rate } => write!(
                formatter,
                "unsupported WAV sample rate: {sample_rate} Hz, accepted {MIN_SAMPLE_RATE} to {MAX_SAMPLE_RATE} Hz"
            ),
            Self::UnsupportedChannelCount { channels } => write!(
                formatter,
                "unsupported WAV channel count: {channels}, at most {MAX_CHANNELS} are accepted"
            ),
            Self::Truncated => write!(formatter, "WAV audio data ends before its declared size"),
            Self::TooLarge => write!(
                formatter,
                "WAV output would exceed the 4 GiB RIFF size limit"
            ),
            Self::FrameCount { declared, actual } => write!(
                formatter,
                "WAV writer received {actual} frames but {declared} were declared"
            ),
            Self::PartialFrame { samples, channels } => write!(
                formatter,
                "{samples} interleaved samples are not a whole number of {channels}-channel frames"
            ),
            Self::BufferTooSmall { samples, channels } => write!(
                formatter,
                "a buffer of {samples} samples cannot hold one {channels}-channel frame"
            ),
            Self::Resample(reason) => write!(formatter, "resampling failed: {reason}"),
            Self::Project(error) => write!(formatter, "project error: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Project(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<purloom_core::Error> for Error {
    fn from(error: purloom_core::Error) -> Self {
        Self::Project(error)
    }
}
