use purloom_engine::{CaptureInput, Choice, DeviceCaps, OutputAnchor, Telemetry};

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
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use purloom_audio_io::{PreparedRecording, RecordingWav};
use purloom_core::{MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
use purloom_engine::{capture_queue, CaptureReader, CaptureSpec, CaptureStatus, Preference};

use super::negotiate::negotiate_with_fallback;
use super::{driver_bits, BackendEvent};
use crate::studio::{InputChannels, InputRoute, RecordingError};

const QUEUE_SECONDS: usize = 10;
const WRITE_FRAMES: usize = 4096;
const IDLE: Duration = Duration::from_millis(5);

pub(crate) type Finished = Result<PreparedRecording, RecordingError>;

struct Shared {
    output: Option<Arc<Telemetry>>,
    skip: AtomicU64,
    armed: AtomicBool,
    finishing: AtomicBool,
    aborted: AtomicBool,
    written: AtomicU64,
    failure: OnceLock<RecordingError>,
}

pub(crate) struct Capture {
    stream: Option<Box<dyn RunningStream>>,
    status: CaptureStatus,
    shared: Arc<Shared>,
    events: Arc<AtomicU32>,
    worker: Option<JoinHandle<()>>,
    finished: Option<Receiver<Finished>>,
    armed: bool,
    output_start: u64,
    pub(crate) rate: u32,
}

impl Capture {
    pub(crate) fn open(
        backend: &mut dyn InputBackend,
        route: &InputRoute,
        folder: &Path,
        preferred_rate: u32,
        output: Option<Arc<Telemetry>>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, RecordingError> {
        let (choice, spec) = input_choice(backend, route, preferred_rate)?;
        let writer = RecordingWav::create(folder, choice.rate, spec.channels())
            .map_err(RecordingError::media)?;
        let capacity = choice.rate as usize * QUEUE_SECONDS;
        let (mut producer, reader) = capture_queue(spec, choice.rate, capacity);
        if let Some(output) = &output {
            producer.stop_on_output_fault(Arc::clone(output));
        }
        let status = reader.status();
        let shared = Arc::new(Shared {
            output,
            skip: AtomicU64::new(0),
            armed: AtomicBool::new(false),
            finishing: AtomicBool::new(false),
            aborted: AtomicBool::new(false),
            written: AtomicU64::new(0),
            failure: OnceLock::new(),
        });
        let channels = usize::from(spec.channels());
        let (send, finished) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("purloom-recording".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || drain(&shared, reader, writer, channels, &send, wake.as_ref())
            })
            .map_err(RecordingError::media)?;
        let events = Arc::new(AtomicU32::new(0));
        let pending = Arc::clone(&events);
        let on_error = Arc::new(move |event| {
            if let Some(bits) = driver_bits(event) {
                pending.fetch_or(bits, Ordering::Release);
            }
        });
        let mut capture = Self {
            stream: None,
            status,
            output_start: shared.output.as_deref().map_or(0, Telemetry::callbacks),
            shared,
            events,
            worker: Some(worker),
            finished: Some(finished),
            armed: false,
            rate: choice.rate,
        };
        capture.stream = Some(
            backend
                .open_input(&route.device_id, &choice, producer, on_error)
                .map_err(RecordingError::input)?,
        );
        Ok(capture)
    }

    pub(crate) fn frames(&self) -> u64 {
        self.shared.written.load(Ordering::Acquire)
    }

    pub(crate) fn interrupted_anchors(&self) -> Option<(OutputAnchor, OutputAnchor)> {
        let output = self.shared.output.as_ref()?;
        if let Some(anchors) = output.recording_anchors_before_fault() {
            return Some(anchors);
        }
        if output.callbacks() == self.output_start {
            return None;
        }
        output.recording_anchors()
    }

    pub(crate) fn first_sample_ns(&self) -> Option<u64> {
        self.status.first_sample_ns()
    }

    pub(crate) fn last_block_ns(&self) -> u64 {
        self.status.last_sample_block_ns()
    }

    pub(crate) fn stop_at(&self, time_ns: u64) {
        self.status.stop_at(time_ns);
    }

    pub(crate) fn ended(&self) -> bool {
        self.status.ended()
    }

    pub(crate) fn arm(&mut self, skip: u64) {
        if self.armed {
            return;
        }
        self.armed = true;
        self.shared.skip.store(skip, Ordering::Release);
        self.shared.armed.store(true, Ordering::Release);
        self.unpark();
    }

    pub(crate) fn check(&self) -> Result<(), RecordingError> {
        use purloom_engine::DriverEvent;

        if let Some(error) = self.shared.failure.get() {
            return Err(error.clone());
        }
        let dropped = self.status.dropped();
        if dropped != 0 {
            return Err(RecordingError::DroppedFrames(dropped));
        }
        if self.status.malformed() {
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
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            return Err(RecordingError::media("the recording worker stopped"));
        }
        Ok(())
    }

    pub(crate) fn close_input(&mut self) -> Result<(), RecordingError> {
        self.check()?;
        drop(self.stream.take());
        self.check()
    }

    pub(crate) fn finish(mut self) -> Result<(Receiver<Finished>, JoinHandle<()>), RecordingError> {
        if self.stream.is_some() {
            self.close_input()?;
        }
        self.shared.finishing.store(true, Ordering::Release);
        self.unpark();
        let worker = self
            .worker
            .take()
            .ok_or_else(|| RecordingError::media("the recording worker stopped"))?;
        let finished = self
            .finished
            .take()
            .ok_or_else(|| RecordingError::media("the recording worker stopped"))?;
        Ok((finished, worker))
    }

    fn unpark(&self) {
        if let Some(worker) = &self.worker {
            worker.thread().unpark();
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        self.shared.aborted.store(true, Ordering::Release);
        worker.thread().unpark();
        let _ = worker.join();
    }
}

fn drain(
    shared: &Shared,
    mut reader: CaptureReader,
    mut writer: RecordingWav,
    channels: usize,
    send: &SyncSender<Finished>,
    wake: &(dyn Fn() + Send + Sync),
) {
    let Some(result) = drain_into(shared, &mut reader, &mut writer, channels) else {
        return;
    };
    let tail = shared
        .output
        .as_ref()
        .and_then(|output| output.fault_time_ns())
        .map_or(0, |fault| reader.status().tail_frames_after(fault));
    let frames = writer.frames().saturating_sub(tail);
    // The session can become idle as soon as it receives an error. Consume
    // the writer first so its staged file is gone even when draining failed.
    let finished = result.and_then(move |()| {
        if frames == 0 {
            return Err(RecordingError::NoAudio);
        }
        writer.finish_prefix(frames).map_err(RecordingError::media)
    });
    if let Err(error) = &finished {
        let _ = shared.failure.set(error.clone());
    }
    let _ = send.send(finished);
    wake();
}

fn drain_into(
    shared: &Shared,
    reader: &mut CaptureReader,
    writer: &mut RecordingWav,
    channels: usize,
) -> Option<Result<(), RecordingError>> {
    let mut samples = Vec::with_capacity(WRITE_FRAMES * channels);
    let mut skip = None;
    loop {
        if shared.aborted.load(Ordering::Acquire) {
            return None;
        }
        let finishing = shared.finishing.load(Ordering::Acquire);
        if skip.is_none() && shared.armed.load(Ordering::Acquire) {
            skip = Some(shared.skip.load(Ordering::Acquire));
        }
        let Some(skip) = skip.as_mut() else {
            if finishing {
                return Some(Err(RecordingError::NoAudio));
            }
            thread::park_timeout(IDLE);
            continue;
        };
        samples.clear();
        let taken = refill(reader, skip, &mut samples, channels);
        if !samples.is_empty() {
            if let Err(error) = writer.write_frames(&samples) {
                return Some(Err(RecordingError::media(error)));
            }
            shared.written.store(writer.frames(), Ordering::Release);
        }
        if taken == 0 {
            if finishing {
                if reader.dropped() != 0 {
                    return Some(Err(RecordingError::DroppedFrames(reader.dropped())));
                }
                if reader.malformed() {
                    return Some(Err(RecordingError::MalformedInput));
                }
                return Some(Ok(()));
            }
            thread::park_timeout(IDLE);
        }
    }
}

fn refill(
    reader: &mut CaptureReader,
    skip: &mut u64,
    samples: &mut Vec<f32>,
    channels: usize,
) -> usize {
    let available = reader.available();
    refill_available(reader, available, skip, samples, channels)
}

fn refill_available(
    reader: &mut CaptureReader,
    available: usize,
    skip: &mut u64,
    samples: &mut Vec<f32>,
    channels: usize,
) -> usize {
    let discard = (*skip).min(available as u64) as usize;
    for _ in 0..discard {
        reader.pop();
    }
    *skip -= discard as u64;
    for _ in 0..(available - discard).min(WRITE_FRAMES) {
        let Some(frame) = reader.pop() else { break };
        samples.extend_from_slice(&frame[..channels]);
    }
    discard + samples.len() / channels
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
    fn failed_recording_removes_the_partial_before_waking_the_session() {
        use std::fs;

        let folder =
            std::env::temp_dir().join(format!("purloom-recording-discard-{}", std::process::id()));
        for (samples, expected) in [
            (&[0.25_f32, 0.25][..], RecordingError::NoAudio),
            (&[0.25_f32][..], RecordingError::MalformedInput),
        ] {
            fs::create_dir(&folder).unwrap();
            let media = folder.join("media");
            let writer = RecordingWav::create(&folder, 48_000, 1).unwrap();
            let partial = fs::read_dir(&media)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            let spec = CaptureSpec::new(2, &[0]).unwrap();
            let (mut input, reader) = capture_queue(spec, 48_000, 8);
            input.push(0, samples, |s| s);
            let shared = Shared {
                output: None,
                skip: AtomicU64::new(1),
                armed: AtomicBool::new(true),
                finishing: AtomicBool::new(true),
                aborted: AtomicBool::new(false),
                written: AtomicU64::new(0),
                failure: OnceLock::new(),
            };
            let (send, receive) = mpsc::sync_channel(1);
            let partial_at_wake = OnceLock::new();
            drain(&shared, reader, writer, 1, &send, &|| {
                partial_at_wake.set(partial.try_exists().unwrap()).unwrap();
            });
            fs::remove_dir(&media).unwrap();
            fs::remove_dir(&folder).unwrap();
            assert_eq!(receive.try_recv().unwrap().err(), Some(expected));
            assert_eq!(partial_at_wake.into_inner(), Some(false));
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

#[cfg(test)]
mod lead_in_snapshot {
    use super::{capture_queue, refill, refill_available, CaptureSpec};

    #[test]
    fn a_block_arriving_during_refill_cannot_bypass_the_remaining_lead_in() {
        let spec = CaptureSpec::new(2, &[0, 1]).unwrap();
        let (mut input, mut reader) = capture_queue(spec, 8_000, 4);
        input.push(1_000_000, &[0.125, -0.125], |s| s);
        let available = reader.available();
        assert_eq!(available, 1);

        reader.stop_at(1_375_000);
        let next = [0.25, -0.25, 0.5, -0.5, 0.75, -0.75];
        input.push(1_125_000, &next, |s| s);
        assert!(reader.ended());
        assert_eq!(reader.available(), 3);

        let mut skip = 2;
        let mut samples = Vec::new();
        let taken = refill_available(&mut reader, available, &mut skip, &mut samples, 2);
        assert!(samples.is_empty(), "premature recording: {samples:?}");
        assert_eq!((taken, skip, reader.available()), (1, 1, 2));

        let taken = refill(&mut reader, &mut skip, &mut samples, 2);
        assert_eq!((taken, skip, reader.available()), (2, 0, 0));
        assert_eq!(samples, [0.5, -0.5]);
        assert_eq!(reader.first_sample_ns(), Some(1_000_000));
        assert_eq!(reader.last_sample_block_ns(), 1_125_000);
        samples.clear();
        assert_eq!(refill(&mut reader, &mut skip, &mut samples, 2), 0);
        assert!(samples.is_empty());
    }
}
