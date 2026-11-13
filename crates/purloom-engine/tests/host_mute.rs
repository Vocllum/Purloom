mod common;
mod host_common;

use std::sync::Arc;

use host_common::{plan_one, render_all, Callback};
use purloom_engine::{
    host_pair, DeviceFormat, DeviceSample, HostControl, ManualClock, Pump, PumpConfig,
};

fn rig(format: DeviceFormat, channels: u16) -> (HostControl, Pump) {
    let clock = Arc::new(ManualClock::new(0));
    host_pair(
        common::config(),
        PumpConfig::new(format, channels),
        plan_one(),
        clock,
    )
    .unwrap()
}

fn script() -> Vec<Callback> {
    vec![
        Callback::frames(480),
        Callback::ragged(129, 1),
        Callback::frames(1),
        Callback::frames(4_097),
    ]
}

fn assert_all_zero<T: Copy + std::fmt::Debug>(label: &str, samples: &[T], key: impl Fn(T) -> i64) {
    assert!(!samples.is_empty(), "{label}: nothing was rendered");
    if let Some(index) = samples.iter().position(|&sample| key(sample) != 0) {
        panic!(
            "{label}: sample {index} is {:?}, expected exactly zero",
            samples[index]
        );
    }
}

fn f32_key(sample: f32) -> i64 {
    i64::from(sample.to_bits())
}

#[test]
fn a_muted_pump_writes_exact_zero_in_every_format_and_channel_layout() {
    for channels in [1_u16, 2, 6] {
        let (mut control, mut pump) = rig(DeviceFormat::F32, channels);
        control.play().unwrap();
        control.set_muted(true);
        let out = render_all(&mut pump, usize::from(channels), &script(), 0.3333_f32);
        assert_all_zero(&format!("f32 x {channels}"), &out, f32_key);

        let (mut control, mut pump) = rig(DeviceFormat::I32, channels);
        control.play().unwrap();
        control.set_muted(true);
        let out = render_all(&mut pump, usize::from(channels), &script(), 123_456_789_i32);
        assert_all_zero(&format!("i32 x {channels}"), &out, i64::from);

        let (mut control, mut pump) = rig(DeviceFormat::I16, channels);
        control.play().unwrap();
        control.set_muted(true);
        let out = render_all(&mut pump, usize::from(channels), &script(), 12_345_i16);
        assert_all_zero(&format!("i16 x {channels}"), &out, i64::from);
    }
}

#[test]
fn the_unmuted_reference_is_loud_in_the_same_scenario() {
    let (mut control, mut pump) = rig(DeviceFormat::F32, 2);
    control.play().unwrap();
    let out = render_all(&mut pump, 2, &script(), 0.3333_f32);
    assert!(out.iter().any(|sample| sample.abs() > 0.05));
    assert!(!control.telemetry().is_muted());
}

#[test]
fn muting_keeps_the_clock_of_the_stream_and_the_meters_of_the_signal() {
    let (mut control, mut pump) = rig(DeviceFormat::F32, 2);
    let (mut reference_control, mut reference_pump) = rig(DeviceFormat::F32, 2);
    control.play().unwrap();
    reference_control.play().unwrap();
    control.set_muted(true);
    let telemetry = control.telemetry();
    assert!(telemetry.is_muted());

    render_all(&mut pump, 2, &script(), 0.3333_f32);
    render_all(&mut reference_pump, 2, &script(), 0.3333_f32);
    let reference = reference_control.telemetry();

    assert_eq!(telemetry.callbacks(), 4);
    assert_eq!(telemetry.frames(), 480 + 129 + 1 + 4_097);
    assert_eq!(telemetry.position(), reference.position());
    assert_eq!(telemetry.position(), 480 + 129 + 1 + 4_097);
    assert_eq!(telemetry.clipped(), reference.clipped());
    let peaks = telemetry.take_peaks();
    assert_eq!(peaks, reference.take_peaks());
    assert!(peaks[0] > 0.0 && peaks[1] > 0.0, "{peaks:?}");
}

fn unmuting_restores_the_unmuted_stream<T: DeviceSample + std::fmt::Debug>(
    format: DeviceFormat,
    channels: u16,
    poison: T,
    key: impl Fn(T) -> i64,
) {
    let (mut control, mut pump) = rig(format, channels);
    let (mut reference_control, mut reference_pump) = rig(format, channels);
    control.play().unwrap();
    reference_control.play().unwrap();
    control.set_muted(true);
    let channels = usize::from(channels);
    let first = [Callback::frames(480), Callback::frames(480)];
    let during = render_all(&mut pump, channels, &first, poison);
    assert_all_zero("while muted", &during, &key);
    render_all(&mut reference_pump, channels, &first, poison);

    control.set_muted(false);
    let after = [
        Callback::frames(480),
        Callback::ragged(129, 1),
        Callback::frames(700),
    ];
    let got = render_all(&mut pump, channels, &after, poison);
    let want = render_all(&mut reference_pump, channels, &after, poison);
    let got: Vec<i64> = got.into_iter().map(&key).collect();
    let want: Vec<i64> = want.into_iter().map(&key).collect();
    assert_eq!(got, want);
    assert!(got.iter().any(|&code| code != 0));
}

#[test]
fn unmuting_returns_the_stream_bit_for_bit_in_f32_stereo() {
    unmuting_restores_the_unmuted_stream(DeviceFormat::F32, 2, 0.3333_f32, f32_key);
}

#[test]
fn unmuting_returns_the_dithered_i16_stream_because_the_dither_counter_never_stopped() {
    unmuting_restores_the_unmuted_stream(DeviceFormat::I16, 2, 12_345_i16, i64::from);
}

#[test]
fn unmuting_returns_the_i32_six_channel_stream() {
    unmuting_restores_the_unmuted_stream(DeviceFormat::I32, 6, 123_456_789_i32, i64::from);
}
