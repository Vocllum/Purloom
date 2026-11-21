use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, ErrorKind, FromSample, Sample as _, SampleFormat, SizedSample, StreamConfig,
    SupportedBufferSize, SupportedStreamConfigRange,
};
use purloom_engine::{
    BufferCaps, BufferChoice, CapRange, CaptureInput, Choice, Clock, DeviceCaps, DeviceFormat,
    DeviceSample, MonotonicClock, Pump,
};

use super::backend::{Backend, BackendError, BackendEvent, EventSink, RunningStream};
use super::input::InputBackend;
use super::listing::{DeviceListing, DeviceReport};
use super::selector::DeviceSelector;
use super::stream::{open_stream, open_with_lent, Lent};

#[cfg(windows)]
const HOST_NAME: &str = "wasapi";
#[cfg(target_os = "macos")]
const HOST_NAME: &str = "coreaudio";
#[cfg(not(any(windows, target_os = "macos")))]
const HOST_NAME: &str = "alsa";

pub struct CpalBackend {
    host: cpal::Host,
}

impl CpalBackend {
    pub fn new() -> Result<Self, BackendError> {
        platform_host().map(|host| Self { host })
    }

    fn device(&self, selector: &DeviceSelector) -> Result<cpal::Device, BackendError> {
        match selector {
            DeviceSelector::Default => self
                .host
                .default_output_device()
                .ok_or(BackendError::DeviceMissing),
            DeviceSelector::Id(text) => {
                let id: cpal::DeviceId = text.parse().map_err(|_| BackendError::DeviceMissing)?;
                self.host
                    .device_by_id(&id)
                    .ok_or(BackendError::DeviceMissing)
            }
        }
    }
}

impl Backend for CpalBackend {
    fn probe(&mut self, selector: &DeviceSelector) -> Result<DeviceCaps, BackendError> {
        caps_of(&self.device(selector)?)
    }

    fn open(
        &mut self,
        selector: &DeviceSelector,
        choice: &Choice,
        pump: Pump,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let device = self.device(selector)?;
        let running = open_stream(choice, pump, |attempt, lent| {
            start(&device, attempt, lent, &events)
        })?;
        Ok(Box::new(running))
    }
}

impl InputBackend for CpalBackend {
    fn devices(&mut self) -> DeviceListing {
        let devices = match self.host.input_devices() {
            Ok(devices) => devices,
            Err(error) => return DeviceListing::Unavailable(error.to_string()),
        };
        let default_id = self
            .host
            .default_input_device()
            .and_then(|device| device.id().ok());
        DeviceListing::Devices(
            devices
                .map(|device| {
                    report(
                        &device,
                        default_id.as_ref(),
                        device.default_input_config().ok(),
                        caps_of_input(&device),
                    )
                })
                .collect(),
        )
    }

    fn probe_input(&mut self, device_id: &str) -> Result<DeviceCaps, BackendError> {
        caps_of_input(&self.device(&DeviceSelector::Id(device_id.to_owned()))?)
    }

    fn open_input(
        &mut self,
        device_id: &str,
        choice: &Choice,
        input: CaptureInput,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError> {
        let device = self.device(&DeviceSelector::Id(device_id.to_owned()))?;
        let running = open_with_lent(choice, input, |attempt, lent| {
            start_input(&device, attempt, lent, &events)
        })?;
        Ok(Box::new(running))
    }
}

// OS and driver quirk: cpal 0.18.2 `default_host()` panics when ALSA cannot load its configuration; `host_from_id` reports it as `HostUnavailable`.
fn platform_host() -> Result<cpal::Host, BackendError> {
    let id: cpal::HostId = HOST_NAME
        .parse()
        .map_err(|error: cpal::Error| backend_error(&error))?;
    cpal::host_from_id(id).map_err(|error| backend_error(&error))
}

fn start(
    device: &cpal::Device,
    choice: &Choice,
    lent: Lent<Pump>,
    events: &EventSink,
) -> Result<cpal::Stream, BackendError> {
    let config = stream_config(choice);
    let sink = Arc::clone(events);
    let on_error = move |error: cpal::Error| sink(event_for(error.kind()));
    let built = match choice.format {
        DeviceFormat::F32 => {
            device.build_output_stream::<f32, _, _>(config, render(lent), on_error, None)
        }
        DeviceFormat::I32 => {
            device.build_output_stream::<i32, _, _>(config, render(lent), on_error, None)
        }
        DeviceFormat::I16 => {
            device.build_output_stream::<i16, _, _>(config, render(lent), on_error, None)
        }
    };
    play(built)
}

fn start_input(
    device: &cpal::Device,
    choice: &Choice,
    lent: Lent<CaptureInput>,
    events: &EventSink,
) -> Result<cpal::Stream, BackendError> {
    let config = stream_config(choice);
    let sink = Arc::clone(events);
    let on_error = move |error: cpal::Error| sink(event_for(error.kind()));
    let built = match choice.format {
        DeviceFormat::F32 => {
            device.build_input_stream::<f32, _, _>(config, capture(lent), on_error, None)
        }
        DeviceFormat::I32 => {
            device.build_input_stream::<i32, _, _>(config, capture(lent), on_error, None)
        }
        DeviceFormat::I16 => {
            device.build_input_stream::<i16, _, _>(config, capture(lent), on_error, None)
        }
    };
    play(built)
}

fn stream_config(choice: &Choice) -> StreamConfig {
    StreamConfig {
        channels: choice.channels,
        sample_rate: choice.rate,
        buffer_size: match choice.buffer {
            BufferChoice::Default => BufferSize::Default,
            BufferChoice::Fixed(frames) => BufferSize::Fixed(frames),
        },
    }
}

fn play(built: Result<cpal::Stream, cpal::Error>) -> Result<cpal::Stream, BackendError> {
    let stream = built.map_err(|error| backend_error(&error))?;
    stream.play().map_err(|error| backend_error(&error))?;
    Ok(stream)
}

fn render<T: DeviceSample + SizedSample + Send + 'static>(
    mut lent: Lent<Pump>,
) -> impl FnMut(&mut [T], &cpal::OutputCallbackInfo) + Send + 'static {
    // Real-time: audio thread. No allocation, locks or logging here; the pump does the work.
    move |out, info| match lent.get_mut() {
        Some(pump) => {
            let stamp = info.timestamp();
            pump.render_with_output_delay(out, nanos(stamp.playback - stamp.callback));
        }
        None => out.fill(T::EQUILIBRIUM),
    }
}

fn capture<T: SizedSample + Send + 'static>(
    mut lent: Lent<CaptureInput>,
) -> impl FnMut(&[T], &cpal::InputCallbackInfo) + Send + 'static
where
    f32: FromSample<T>,
{
    let clock = MonotonicClock::new();
    // Real-time: the timestamp uses the playback clock origin; samples go only to the bounded queue.
    move |samples, info| {
        let now = clock.now_ns();
        let stamp = info.timestamp();
        if let Some(input) = lent.get_mut() {
            input.push(
                now.saturating_sub(nanos(stamp.callback - stamp.capture)),
                samples,
                f32::from_sample,
            );
        }
    }
}

fn nanos(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn caps_of_input(device: &cpal::Device) -> Result<DeviceCaps, BackendError> {
    let ranges = device
        .supported_input_configs()
        .map_err(|error| backend_error(&error))?;
    let default_rate = device
        .default_input_config()
        .ok()
        .map(|config| config.sample_rate());
    Ok(caps_from_ranges(ranges, default_rate))
}

fn caps_of(device: &cpal::Device) -> Result<DeviceCaps, BackendError> {
    let ranges = device
        .supported_output_configs()
        .map_err(|error| backend_error(&error))?;
    let default_rate = device
        .default_output_config()
        .ok()
        .map(|config| config.sample_rate());
    Ok(caps_from_ranges(ranges, default_rate))
}

pub fn caps_from_ranges(
    ranges: impl IntoIterator<Item = SupportedStreamConfigRange>,
    default_rate: Option<u32>,
) -> DeviceCaps {
    DeviceCaps {
        default_rate,
        ranges: ranges.into_iter().map(cap_range).collect(),
    }
}

fn cap_range(range: SupportedStreamConfigRange) -> CapRange {
    CapRange {
        channels: range.channels(),
        rate_min: range.min_sample_rate(),
        rate_max: range.max_sample_rate(),
        format: device_format(range.sample_format()),
        buffer: match *range.buffer_size() {
            SupportedBufferSize::Range { min, max } => BufferCaps::Range { min, max },
            SupportedBufferSize::Unknown => BufferCaps::Unknown,
        },
    }
}

fn device_format(format: SampleFormat) -> Option<DeviceFormat> {
    match format {
        SampleFormat::F32 => Some(DeviceFormat::F32),
        SampleFormat::I32 => Some(DeviceFormat::I32),
        SampleFormat::I16 => Some(DeviceFormat::I16),
        _ => None,
    }
}

pub fn event_for(kind: ErrorKind) -> BackendEvent {
    match kind {
        ErrorKind::DeviceNotAvailable => BackendEvent::Lost,
        ErrorKind::StreamInvalidated => BackendEvent::Rebuild,
        ErrorKind::DeviceChanged => BackendEvent::Rerouted,
        ErrorKind::Xrun => BackendEvent::Xrun,
        ErrorKind::RealtimeDenied => BackendEvent::RealtimeDenied,
        _ => BackendEvent::Other,
    }
}

pub fn backend_error(error: &cpal::Error) -> BackendError {
    match error.kind() {
        ErrorKind::DeviceNotAvailable => BackendError::DeviceMissing,
        ErrorKind::HostUnavailable => BackendError::HostUnavailable,
        ErrorKind::UnsupportedConfig => BackendError::UnsupportedConfig,
        ErrorKind::DeviceBusy => BackendError::Busy,
        ErrorKind::PermissionDenied => BackendError::Permission,
        _ => BackendError::Other(error.to_string()),
    }
}

pub(super) fn list_output_devices() -> DeviceListing {
    let host = match platform_host() {
        Ok(host) => host,
        Err(error) => return DeviceListing::Unavailable(error.to_string()),
    };
    let devices = match host.output_devices() {
        Ok(devices) => devices,
        Err(error) => return DeviceListing::Unavailable(error.to_string()),
    };
    let default_id = host
        .default_output_device()
        .and_then(|device| device.id().ok());
    DeviceListing::Devices(
        devices
            .map(|device| {
                report(
                    &device,
                    default_id.as_ref(),
                    device.default_output_config().ok(),
                    caps_of(&device),
                )
            })
            .collect(),
    )
}

fn report(
    device: &cpal::Device,
    default_id: Option<&cpal::DeviceId>,
    default_config: Option<cpal::SupportedStreamConfig>,
    caps: Result<DeviceCaps, BackendError>,
) -> DeviceReport {
    let id = device.id().ok();
    DeviceReport {
        id: id
            .as_ref()
            .map_or_else(|| "(no id)".to_owned(), ToString::to_string),
        description: device.to_string(),
        is_default: id.is_some() && id.as_ref() == default_id,
        default_config: default_config.map(|config| {
            format!(
                "{} Hz {} ch {}",
                config.sample_rate(),
                config.channels(),
                config.sample_format()
            )
        }),
        caps: caps.map_err(|error| error.to_string()),
    }
}
