// moved attr: [cfg(any(windows, target_os = "macos", feature = "linux-audio"))]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::{ErrorKind, SampleFormat, SupportedBufferSize, SupportedStreamConfigRange};
use purloom_app::{
    backend_error, caps_from_ranges, enumerate_output_devices, event_for, format_listing, Backend,
    BackendError, BackendEvent, CpalBackend, DeviceListing, DeviceSelector,
};
use purloom_engine::{
    negotiate, BufferCaps, BufferChoice, CapRange, Choice, DeviceCaps, DeviceFormat, Engine,
    EngineConfig, MonotonicClock, NegotiateError, Preference, Pump, PumpConfig, RenderPlan,
};

const ALL_KINDS: [ErrorKind; 14] = [
    ErrorKind::DeviceBusy,
    ErrorKind::DeviceChanged,
    ErrorKind::DeviceNotAvailable,
    ErrorKind::HostUnavailable,
    ErrorKind::InvalidInput,
    ErrorKind::PermissionDenied,
    ErrorKind::RealtimeDenied,
    ErrorKind::ResourceExhausted,
    ErrorKind::StreamInvalidated,
    ErrorKind::UnsupportedConfig,
    ErrorKind::UnsupportedOperation,
    ErrorKind::Xrun,
    ErrorKind::BackendError,
    ErrorKind::Other,
];

#[test]
fn every_error_kind_maps_to_its_event() {
    let expected = [
        (ErrorKind::DeviceBusy, BackendEvent::Other),
        (ErrorKind::DeviceChanged, BackendEvent::Rerouted),
        (ErrorKind::DeviceNotAvailable, BackendEvent::Lost),
        (ErrorKind::HostUnavailable, BackendEvent::Other),
        (ErrorKind::InvalidInput, BackendEvent::Other),
        (ErrorKind::PermissionDenied, BackendEvent::Other),
        (ErrorKind::RealtimeDenied, BackendEvent::RealtimeDenied),
        (ErrorKind::ResourceExhausted, BackendEvent::Other),
        (ErrorKind::StreamInvalidated, BackendEvent::Rebuild),
        (ErrorKind::UnsupportedConfig, BackendEvent::Other),
        (ErrorKind::UnsupportedOperation, BackendEvent::Other),
        (ErrorKind::Xrun, BackendEvent::Xrun),
        (ErrorKind::BackendError, BackendEvent::Other),
        (ErrorKind::Other, BackendEvent::Other),
    ];
    assert_eq!(expected.len(), ALL_KINDS.len());
    for ((kind, event), listed) in expected.into_iter().zip(ALL_KINDS) {
        assert_eq!(kind, listed);
        assert_eq!(event_for(kind), event, "{kind:?}");
    }
}

#[test]
fn every_error_kind_maps_to_its_backend_error() {
    let expected = [
        (ErrorKind::DeviceBusy, BackendError::Busy),
        (ErrorKind::DeviceNotAvailable, BackendError::DeviceMissing),
        (ErrorKind::HostUnavailable, BackendError::HostUnavailable),
        (ErrorKind::PermissionDenied, BackendError::Permission),
        (
            ErrorKind::UnsupportedConfig,
            BackendError::UnsupportedConfig,
        ),
    ];
    for (kind, error) in &expected {
        assert_eq!(
            backend_error(&cpal::Error::new(*kind)),
            error.clone(),
            "{kind:?}"
        );
        assert_eq!(
            backend_error(&cpal::Error::with_message(*kind, "with a message")),
            error.clone(),
            "{kind:?}"
        );
    }
    for kind in ALL_KINDS
        .into_iter()
        .filter(|kind| !expected.iter().any(|(listed, _)| listed == kind))
    {
        assert_eq!(
            backend_error(&cpal::Error::with_message(kind, "the driver said so")),
            BackendError::Other("the driver said so".to_owned()),
            "{kind:?}"
        );
    }
    assert_eq!(
        backend_error(&cpal::Error::new(ErrorKind::Other)),
        BackendError::Other(ErrorKind::Other.to_string())
    );
}

const FORMATS: [(SampleFormat, Option<DeviceFormat>); 15] = [
    (SampleFormat::I8, None),
    (SampleFormat::I16, Some(DeviceFormat::I16)),
    (SampleFormat::I24, None),
    (SampleFormat::I32, Some(DeviceFormat::I32)),
    (SampleFormat::I64, None),
    (SampleFormat::U8, None),
    (SampleFormat::U16, None),
    (SampleFormat::U24, None),
    (SampleFormat::U32, None),
    (SampleFormat::U64, None),
    (SampleFormat::F32, Some(DeviceFormat::F32)),
    (SampleFormat::F64, None),
    (SampleFormat::DsdU8, None),
    (SampleFormat::DsdU16, None),
    (SampleFormat::DsdU32, None),
];

fn cpal_range(
    channels: u16,
    min: u32,
    max: u32,
    buffer: SupportedBufferSize,
    format: SampleFormat,
) -> SupportedStreamConfigRange {
    SupportedStreamConfigRange::new(channels, min, max, buffer, format)
}

#[test]
fn only_f32_i32_and_i16_become_formats_of_the_engine() {
    for (sample_format, expected) in FORMATS {
        let caps = caps_from_ranges(
            [cpal_range(
                2,
                44_100,
                48_000,
                SupportedBufferSize::Unknown,
                sample_format,
            )],
            None,
        );
        assert_eq!(caps.ranges.len(), 1, "{sample_format:?}");
        assert_eq!(caps.ranges[0].format, expected, "{sample_format:?}");
    }
}

#[test]
fn ranges_keep_their_channels_rates_and_buffer_limits_exactly() {
    let caps = caps_from_ranges(
        [
            cpal_range(
                2,
                1,
                u32::MAX,
                SupportedBufferSize::Range {
                    min: 16,
                    max: 8_192,
                },
                SampleFormat::F32,
            ),
            cpal_range(
                8,
                44_100,
                44_100,
                SupportedBufferSize::Unknown,
                SampleFormat::I16,
            ),
            cpal_range(
                1,
                96_000,
                48_000,
                SupportedBufferSize::Range { min: 900, max: 300 },
                SampleFormat::I32,
            ),
        ],
        Some(48_000),
    );
    assert_eq!(
        caps,
        DeviceCaps {
            default_rate: Some(48_000),
            ranges: vec![
                CapRange {
                    channels: 2,
                    rate_min: 1,
                    rate_max: u32::MAX,
                    format: Some(DeviceFormat::F32),
                    buffer: BufferCaps::Range {
                        min: 16,
                        max: 8_192
                    },
                },
                CapRange {
                    channels: 8,
                    rate_min: 44_100,
                    rate_max: 44_100,
                    format: Some(DeviceFormat::I16),
                    buffer: BufferCaps::Unknown,
                },
                CapRange {
                    channels: 1,
                    rate_min: 96_000,
                    rate_max: 48_000,
                    format: Some(DeviceFormat::I32),
                    buffer: BufferCaps::Range { min: 900, max: 300 },
                },
            ],
        }
    );
}

#[test]
fn an_empty_list_is_an_empty_set_of_ranges_and_keeps_the_default_rate() {
    let caps = caps_from_ranges(Vec::new(), Some(44_100));
    assert_eq!(caps.default_rate, Some(44_100));
    assert!(caps.ranges.is_empty());
    assert_eq!(
        negotiate(&caps, &Preference::default()),
        Err(NegotiateError::NoRanges)
    );
    assert_eq!(caps_from_ranges(Vec::new(), None).default_rate, None);
}

#[test]
fn typical_cpal_listings_negotiate_to_the_expected_stream() {
    let buffer = SupportedBufferSize::Range {
        min: 32,
        max: 4_096,
    };
    let alsa_like = caps_from_ranges(
        [
            cpal_range(2, 4_000, 192_000, buffer, SampleFormat::I16),
            cpal_range(2, 4_000, 192_000, buffer, SampleFormat::I32),
            cpal_range(2, 4_000, 192_000, buffer, SampleFormat::F32),
            cpal_range(2, 4_000, 192_000, buffer, SampleFormat::U8),
        ],
        Some(44_100),
    );
    assert_eq!(
        negotiate(&alsa_like, &Preference::default()),
        Ok(Choice {
            rate: 44_100,
            channels: 2,
            format: DeviceFormat::F32,
            buffer: BufferChoice::Fixed(512),
        })
    );
    let wasapi_like = caps_from_ranges(
        [
            cpal_range(
                2,
                48_000,
                48_000,
                SupportedBufferSize::Unknown,
                SampleFormat::F32,
            ),
            cpal_range(
                2,
                48_000,
                48_000,
                SupportedBufferSize::Unknown,
                SampleFormat::I16,
            ),
        ],
        Some(48_000),
    );
    assert_eq!(
        negotiate(&wasapi_like, &Preference::default()),
        Ok(Choice {
            rate: 48_000,
            channels: 2,
            format: DeviceFormat::F32,
            buffer: BufferChoice::Default,
        })
    );
    let only_wide_formats = caps_from_ranges(
        [
            cpal_range(2, 44_100, 48_000, buffer, SampleFormat::I24),
            cpal_range(2, 44_100, 48_000, buffer, SampleFormat::F64),
        ],
        Some(48_000),
    );
    assert_eq!(
        negotiate(&only_wide_formats, &Preference::default()),
        Err(NegotiateError::NoUsableFormat)
    );
}

fn platform_id(device: &str) -> DeviceSelector {
    let host = if cfg!(windows) {
        "wasapi"
    } else if cfg!(target_os = "macos") {
        "coreaudio"
    } else {
        "alsa"
    };
    DeviceSelector::Id(format!("{host}:{device}"))
}

#[test]
fn probing_never_panics_and_a_missing_device_is_an_ordinary_error() {
    let mut backend = match CpalBackend::new() {
        Ok(backend) => backend,
        Err(error) => {
            assert_eq!(error, BackendError::HostUnavailable);
            return;
        }
    };
    match backend.probe(&DeviceSelector::Default) {
        Ok(caps) => assert!(caps.ranges.len() < 10_000),
        Err(error) => assert!(
            matches!(
                error,
                BackendError::DeviceMissing
                    | BackendError::HostUnavailable
                    | BackendError::Busy
                    | BackendError::Permission
                    | BackendError::UnsupportedConfig
                    | BackendError::Other(_)
            ),
            "{error:?}"
        ),
    }
    assert_eq!(
        backend.probe(&platform_id("no-such-device-0123456789")),
        Err(BackendError::DeviceMissing)
    );
    assert_eq!(
        backend.probe(&DeviceSelector::Id(
            "jack:no-such-host-on-purpose".to_owned()
        )),
        Err(BackendError::DeviceMissing)
    );
}

#[test]
fn the_device_listing_is_devices_or_an_unavailable_system_and_never_the_unbuilt_message() {
    let listing = enumerate_output_devices();
    let text = format_listing(&listing);
    match &listing {
        DeviceListing::NotBuilt => panic!("the audio backend is built in this configuration"),
        DeviceListing::Unavailable(_) => assert!(text.starts_with("audio system unavailable: ")),
        DeviceListing::Devices(devices) if devices.is_empty() => {
            assert_eq!(text, "no output devices\n");
        }
        DeviceListing::Devices(devices) => assert_eq!(text.lines().count(), devices.len()),
    }
}

fn opted_in() -> bool {
    std::env::var("PURLOOM_AUDIO_TESTS").as_deref() == Ok("1")
}

fn chosen_device() -> DeviceSelector {
    std::env::var("PURLOOM_AUDIO_DEVICE")
        .map(|text| text.parse().unwrap())
        .unwrap_or(DeviceSelector::Default)
}

fn silent_pump(choice: &Choice) -> Pump {
    let (_, processor) = Engine::new(EngineConfig::new(choice.rate), RenderPlan::empty()).unwrap();
    Pump::new(
        processor,
        choice.rate,
        PumpConfig::new(choice.format, choice.channels),
        Arc::new(MonotonicClock::new()),
    )
    .unwrap()
}

fn skip_when_there_is_no_device<T>(outcome: Result<T, BackendError>) -> Option<T> {
    match outcome {
        Ok(value) => Some(value),
        Err(BackendError::DeviceMissing | BackendError::HostUnavailable) => None,
        Err(error) => panic!("{error}"),
    }
}

fn play_silence_for_a_while(buffer: Option<BufferChoice>) {
    let selector = chosen_device();
    let Some(mut backend) = skip_when_there_is_no_device(CpalBackend::new()) else {
        return;
    };
    let Some(caps) = skip_when_there_is_no_device(backend.probe(&selector)) else {
        return;
    };
    let mut choice = negotiate(&caps, &Preference::default()).unwrap();
    if let Some(buffer) = buffer {
        choice.buffer = buffer;
    }
    let pump = silent_pump(&choice);
    let telemetry = pump.telemetry();
    let events = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&events);
    let sink: purloom_app::EventSink = Arc::new(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let running = backend
        .open(&selector, &choice, pump, sink)
        .unwrap_or_else(|error| panic!("a probed device did not open: {error}"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while telemetry.callbacks() < 20 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(running);
    assert!(telemetry.callbacks() >= 20, "{}", telemetry.callbacks());
    assert_eq!(telemetry.take_peaks(), [0.0, 0.0]);
    assert_eq!(telemetry.clipped(), 0);
}

#[test]
#[ignore = "opens an output device and writes digital silence; set PURLOOM_AUDIO_TESTS=1, optionally PURLOOM_AUDIO_DEVICE=<id>"]
fn an_output_device_runs_a_stream_of_digital_silence() {
    if opted_in() {
        play_silence_for_a_while(None);
    }
}

#[test]
#[ignore = "opens an output device and writes digital silence; set PURLOOM_AUDIO_TESTS=1, optionally PURLOOM_AUDIO_DEVICE=<id>"]
fn an_output_device_runs_a_stream_of_digital_silence_with_the_default_buffer() {
    if opted_in() {
        play_silence_for_a_while(Some(BufferChoice::Default));
    }
}

#[test]
#[ignore = "opens an output device and writes digital silence; set PURLOOM_AUDIO_TESTS=1, optionally PURLOOM_AUDIO_DEVICE=<id>"]
fn an_output_device_that_refuses_a_fixed_buffer_runs_with_the_default_buffer() {
    if opted_in() {
        play_silence_for_a_while(Some(BufferChoice::Fixed(u32::MAX)));
    }
}
