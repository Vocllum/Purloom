use std::fmt;

use crate::plan::{MAX_ENGINE_RATE, MIN_ENGINE_RATE};
use crate::DeviceFormat;

pub const DEFAULT_BUFFER_TARGET: u32 = 512;

const FALLBACK_RATES: [u32; 6] = [48_000, 44_100, 96_000, 88_200, 192_000, 176_400];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferCaps {
    Unknown,
    Range { min: u32, max: u32 },
}

/// One family of output configurations a device offers; `format` is `None` for formats the host cannot produce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapRange {
    pub channels: u16,
    pub rate_min: u32,
    pub rate_max: u32,
    pub format: Option<DeviceFormat>,
    pub buffer: BufferCaps,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceCaps {
    pub default_rate: Option<u32>,
    pub ranges: Vec<CapRange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preference {
    pub rate: Option<u32>,
    pub buffer_target: u32,
}

impl Default for Preference {
    fn default() -> Self {
        Self {
            rate: None,
            buffer_target: DEFAULT_BUFFER_TARGET,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferChoice {
    Default,
    Fixed(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub rate: u32,
    pub channels: u16,
    pub format: DeviceFormat,
    pub buffer: BufferChoice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NegotiateError {
    NoRanges,
    NoUsableFormat,
    NoUsableRate,
}

impl fmt::Display for NegotiateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoRanges => "the device reports no output configurations",
            Self::NoUsableFormat => "the device offers no f32, i32 or i16 output",
            Self::NoUsableRate => "the device offers no sample rate the engine can run at",
        })
    }
}

impl std::error::Error for NegotiateError {}

/// Picks the output configuration for a device; the result does not depend on the order of `caps.ranges`.
pub fn negotiate(caps: &DeviceCaps, preference: &Preference) -> Result<Choice, NegotiateError> {
    if caps.ranges.is_empty() {
        return Err(NegotiateError::NoRanges);
    }
    let usable: Vec<(&CapRange, DeviceFormat)> = caps
        .ranges
        .iter()
        .filter_map(|range| usable_format(range).map(|format| (range, format)))
        .collect();
    if usable.is_empty() {
        return Err(NegotiateError::NoUsableFormat);
    }
    let rate = choose_rate(&usable, caps.default_rate, preference.rate)
        .ok_or(NegotiateError::NoUsableRate)?;
    let target = preference.buffer_target;
    let (range, format) = usable
        .iter()
        .filter(|(range, _)| covers(range, rate))
        .min_by_key(|(range, format)| {
            (
                channel_rank(range.channels),
                format_rank(*format),
                buffer_rank(buffer_choice(range.buffer, target), target),
            )
        })
        .ok_or(NegotiateError::NoUsableRate)?;
    Ok(Choice {
        rate,
        channels: range.channels,
        format: *format,
        buffer: buffer_choice(range.buffer, target),
    })
}

/// Runs `open` once, and once more with the default buffer when a fixed buffer was refused as unsupported.
pub fn open_with_default_fallback<T, E>(
    choice: &Choice,
    mut open: impl FnMut(&Choice) -> Result<T, E>,
    is_unsupported: impl Fn(&E) -> bool,
) -> Result<T, E> {
    match open(choice) {
        Err(error) if matches!(choice.buffer, BufferChoice::Fixed(_)) && is_unsupported(&error) => {
            open(&Choice {
                buffer: BufferChoice::Default,
                ..*choice
            })
        }
        outcome => outcome,
    }
}

fn usable_format(range: &CapRange) -> Option<DeviceFormat> {
    range.format.filter(|_| range.channels > 0)
}

fn covers(range: &CapRange, rate: u32) -> bool {
    range.rate_min <= rate && rate <= range.rate_max
}

fn choose_rate(
    usable: &[(&CapRange, DeviceFormat)],
    default_rate: Option<u32>,
    preferred: Option<u32>,
) -> Option<u32> {
    let offered = |rate: u32| {
        (MIN_ENGINE_RATE..=MAX_ENGINE_RATE).contains(&rate)
            && usable.iter().any(|(range, _)| covers(range, rate))
    };
    preferred
        .into_iter()
        .chain(default_rate)
        .chain(FALLBACK_RATES)
        .find(|&rate| offered(rate))
}

fn channel_rank(channels: u16) -> (u8, u16) {
    match channels {
        2 => (0, 0),
        3.. => (1, channels),
        _ => (2, 0),
    }
}

fn format_rank(format: DeviceFormat) -> u8 {
    match format {
        DeviceFormat::F32 => 0,
        DeviceFormat::I32 => 1,
        DeviceFormat::I16 => 2,
    }
}

fn buffer_choice(caps: BufferCaps, target: u32) -> BufferChoice {
    match caps {
        BufferCaps::Range { min, max } if min.max(1) <= max => {
            BufferChoice::Fixed(target.clamp(min.max(1), max))
        }
        BufferCaps::Range { .. } | BufferCaps::Unknown => BufferChoice::Default,
    }
}

fn buffer_rank(choice: BufferChoice, target: u32) -> (bool, u32, u32) {
    match choice {
        BufferChoice::Fixed(frames) => (false, frames.abs_diff(target), frames),
        BufferChoice::Default => (true, 0, 0),
    }
}
