use purloom_engine::{CaptureInput, Choice, DeviceCaps};

use super::{BackendError, DeviceListing, EventSink, RunningStream};

pub trait InputBackend {
    fn devices(&mut self) -> DeviceListing;
    fn probe_input(&mut self, device_id: &str) -> Result<DeviceCaps, BackendError>;
    fn open_input(
        &mut self,
        device_id: &str,
        choice: &Choice,
        input: CaptureInput,
        events: EventSink,
    ) -> Result<Box<dyn RunningStream>, BackendError>;
}

#[cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
pub(crate) fn real_input() -> Result<Box<dyn InputBackend>, String> {
    super::CpalBackend::new()
        .map(|backend| Box::new(backend) as Box<dyn InputBackend>)
        .map_err(|error| error.to_string())
}

#[cfg(not(any(windows, target_os = "macos", feature = "linux-audio")))]
pub(crate) fn real_input() -> Result<Box<dyn InputBackend>, String> {
    Err(super::NOT_BUILT_MESSAGE.to_owned())
}

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use purloom_audio_io::RecordingWav;
use purloom_core::{MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
use purloom_engine::{capture_queue, CaptureReader, CaptureSpec, Preference};

use super::negotiate::negotiate_with_fallback;
use super::{driver_bits, BackendEvent};
use crate::studio::{InputChannels, InputRoute, RecordingError};

const QUEUE_FRAMES: usize = 131_072;
const WRITE_FRAMES: usize = 4096;

pub(crate) struct Capture {
    stream: Option<Box<dyn RunningStream>>,
    input: CaptureReader,
    events: Arc<AtomicU32>,
    writer: RecordingWav,
    samples: Vec<f32>,
    pub(crate) rate: u32,
    channels: usize,
}

impl Capture {
    pub(crate) fn open(
        backend: &mut dyn InputBackend,
        route: &InputRoute,
        folder: &Path,
        preferred_rate: u32,
    ) -> Result<Self, RecordingError> {
        let (choice, spec) = input_choice(backend, route, preferred_rate)?;
        let writer = RecordingWav::create(folder, choice.rate, spec.channels())
            .map_err(RecordingError::media)?;
        let (producer, input) = capture_queue(spec, choice.rate, QUEUE_FRAMES);
        let events = Arc::new(AtomicU32::new(0));
        let pending = Arc::clone(&events);
        let on_error = Arc::new(move |event| {
            if let Some(bits) = driver_bits(event) {
                pending.fetch_or(bits, Ordering::Release);
            }
        });
        let stream = backend
            .open_input(&route.device_id, &choice, producer, on_error)
            .map_err(RecordingError::input)?;
        let channels = usize::from(spec.channels());
        Ok(Self {
            stream: Some(stream),
            input,
            events,
            writer,
            samples: Vec::with_capacity(WRITE_FRAMES * channels),
            rate: choice.rate,
            channels,
        })
    }

    pub(crate) fn frames(&self) -> u64 {
        self.writer.frames()
    }

    pub(crate) fn first_sample_ns(&self) -> Option<u64> {
        self.input.first_sample_ns()
    }

    pub(crate) fn last_block_ns(&self) -> u64 {
        self.input.last_sample_block_ns()
    }

    pub(crate) fn stop_at(&self, time_ns: u64) {
        self.input.stop_at(time_ns);
    }

    pub(crate) fn ended(&self) -> bool {
        self.input.ended()
    }

    pub(crate) fn check(&self) -> Result<(), RecordingError> {
        use purloom_engine::DriverEvent;

        let dropped = self.input.dropped();
        if dropped != 0 {
            return Err(RecordingError::DroppedFrames(dropped));
        }
        if self.input.malformed() {
            return Err(RecordingError::MalformedInput);
        }
        let events = self.events.load(Ordering::Acquire);
        let event = [
            (DriverEvent::LOST, BackendEvent::Lost),
            (DriverEvent::REBUILD, BackendEvent::Rebuild),
            (DriverEvent::REROUTED, BackendEvent::Rerouted),
            (DriverEvent::XRUN, BackendEvent::Xrun),
            (DriverEvent::OTHER, BackendEvent::Other),
        ]
        .into_iter()
        .find_map(|(bits, event)| (events & bits != 0).then_some(event));
        if let Some(event) = event {
            return Err(RecordingError::InputInterrupted(event));
        }
        if self.stream.as_ref().is_some_and(|stream| stream.released()) {
            return Err(RecordingError::InputInterrupted(BackendEvent::Lost));
        }
        Ok(())
    }

    pub(crate) fn drain(&mut self, skip: &mut u64) -> Result<(), RecordingError> {
        let mut remaining = self.input.available();
        let discard = (*skip).min(remaining as u64) as usize;
        for _ in 0..discard {
            self.input.pop();
        }
        *skip -= discard as u64;
        remaining -= discard;
        while remaining > 0 {
            self.samples.clear();
            let batch = remaining.min(WRITE_FRAMES);
            for _ in 0..batch {
                let Some(frame) = self.input.pop() else { break };
                self.samples.extend_from_slice(&frame[..self.channels]);
            }
            self.writer
                .write_frames(&self.samples)
                .map_err(RecordingError::media)?;
            remaining -= batch;
        }
        Ok(())
    }

    pub(crate) fn into_writer(mut self, skip: &mut u64) -> Result<RecordingWav, RecordingError> {
        self.check()?;
        drop(self.stream.take());
        self.check()?;
        self.drain(skip)?;
        if self.frames() == 0 {
            return Err(RecordingError::NoAudio);
        }
        Ok(self.writer)
    }
}

fn recordable_caps(mut caps: DeviceCaps) -> DeviceCaps {
    caps.ranges.retain_mut(|range| {
        range.rate_min = range.rate_min.max(MIN_SAMPLE_RATE);
        range.rate_max = range.rate_max.min(MAX_SAMPLE_RATE);
        range.channels > 0 && range.format.is_some() && range.rate_min <= range.rate_max
    });
    caps
}

pub(crate) fn recording_channels(caps: DeviceCaps) -> Result<u16, String> {
    recordable_caps(caps)
        .ranges
        .iter()
        .map(|range| range.channels)
        .max()
        .ok_or_else(|| "the device offers no recordable input configuration".to_owned())
}

fn input_choice(
    backend: &mut dyn InputBackend,
    route: &InputRoute,
    preferred_rate: u32,
) -> Result<(Choice, CaptureSpec), RecordingError> {
    if route.device_id.trim().is_empty() {
        return Err(RecordingError::InvalidInput);
    }
    let (channels, count) = match route.channels {
        InputChannels::Mono(channel) => ([channel, 0], 1),
        InputChannels::Stereo(channels) => (channels, 2),
    };
    let channels = &channels[..count];
    let mut caps = recordable_caps(
        backend
            .probe_input(&route.device_id)
            .map_err(RecordingError::input)?,
    );
    caps.ranges
        .retain(|range| CaptureSpec::new(range.channels, channels).is_some());
    let preference = Preference {
        rate: Some(preferred_rate),
        ..Preference::default()
    };
    let choice = negotiate_with_fallback(&caps, &preference, &[])
        .map_err(|_| RecordingError::InvalidInput)?;
    let spec = CaptureSpec::new(choice.channels, channels).ok_or(RecordingError::InvalidInput)?;
    Ok((choice, spec))
}

#[cfg(test)]
mod tests {
    use purloom_engine::{BufferCaps, BufferChoice, CapRange, DeviceFormat};

    use super::*;

    struct MockInputBackend {
        caps: Result<DeviceCaps, BackendError>,
    }

    impl InputBackend for MockInputBackend {
        fn devices(&mut self) -> DeviceListing {
            DeviceListing::Devices(Vec::new())
        }

        fn probe_input(&mut self, _device_id: &str) -> Result<DeviceCaps, BackendError> {
            self.caps.clone()
        }

        fn open_input(
            &mut self,
            _device_id: &str,
            _choice: &Choice,
            _input: CaptureInput,
            _events: EventSink,
        ) -> Result<Box<dyn RunningStream>, BackendError> {
            Err(BackendError::UnsupportedConfig)
        }
    }

    #[test]
    fn input_choice_falls_back_on_nonstandard_rates_and_rejects_inverted_ranges() {
        let mut backend = MockInputBackend {
            caps: Ok(DeviceCaps {
                default_rate: None,
                ranges: vec![
                    // Inverted range (rate_min > rate_max) must be filtered out cleanly.
                    CapRange {
                        channels: 2,
                        rate_min: 96_000,
                        rate_max: 44_100,
                        format: Some(DeviceFormat::F32),
                        buffer: BufferCaps::Range { min: 64, max: 4096 },
                    },
                    // Non-standard valid range 24_000..=32_000.
                    CapRange {
                        channels: 2,
                        rate_min: 24_000,
                        rate_max: 32_000,
                        format: Some(DeviceFormat::F32),
                        buffer: BufferCaps::Range { min: 64, max: 4096 },
                    },
                ],
            }),
        };
        let route = InputRoute {
            device_id: "mic-1".to_owned(),
            channels: InputChannels::Stereo([0, 1]),
        };
        let (choice, spec) = input_choice(&mut backend, &route, 48_000).unwrap();
        assert_eq!(choice.rate, 32_000);
        assert_eq!(choice.channels, 2);
        assert_eq!(choice.format, DeviceFormat::F32);
        assert_eq!(choice.buffer, BufferChoice::Fixed(512));
        assert_eq!(spec.channels(), 2);

        // Only inverted rate_min > rate_max ranges -> RecordingError::InvalidInput without panic.
        let mut inverted_only = MockInputBackend {
            caps: Ok(DeviceCaps {
                default_rate: None,
                ranges: vec![CapRange {
                    channels: 2,
                    rate_min: 48_000,
                    rate_max: 44_100,
                    format: Some(DeviceFormat::F32),
                    buffer: BufferCaps::Range { min: 64, max: 4096 },
                }],
            }),
        };
        assert_eq!(
            input_choice(&mut inverted_only, &route, 48_000).err(),
            Some(RecordingError::InvalidInput)
        );
    }
}
