mod common;
mod compile_common;
mod host_common;

use std::path::PathBuf;
use std::sync::Arc;

use compile_common::{Studio, BUDGET};
use host_common::{
    assert_same, clamp_oracle, clipped_frames, cycle, exact_code, i16_code, i32_code, map_f32,
    map_i16, map_i32, pump_on, render_all, tpdf_numerator, wav_codes, wav_codes_24, Callback,
};
use purloom_audio_io::{AssetStore, Pcm};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, prepare_assets, DeviceFormat, DeviceSample, Engine, ManualClock, Pump, PumpConfig,
    RenderPlan, Telemetry,
};

const FRAMES: usize = 3_000;

const PINNED_FRAMES: [(f32, f32); 8] = [
    (0.5, -0.5),
    (0.25, 0.75),
    (1.0, -1.0),
    (0.0, 0.0),
    (0.001, -0.001),
    (32767.0 / 32768.0, -32767.0 / 32768.0),
    (0.123_456_79, -0.987_654_3),
    (1.0 / 131_072.0, 3.0 / 65_536.0),
];
const PINNED_I16_STEREO: [i16; 16] = [
    16384, -16384, 8192, 24577, 32767, -32768, -1, 1, 33, -33, 32767, -32766, 4045, -32364, 1, 1,
];
const PINNED_I16_SIX: [i16; 16] = [
    16384, -16384, 8191, 24577, 32767, -32768, 0, 0, 33, -33, 32767, -32767, 4046, -32364, 1, 2,
];
const PINNED_I16_MONO: [i16; 8] = [0, 16384, 0, 1, 0, 0, -14160, 1];
const PINNED_I32_STEREO: [i32; 16] = [
    1073741824,
    -1073741824,
    536870912,
    1610612736,
    2147483647,
    -2147483648,
    0,
    0,
    2147484,
    -2147484,
    2147418112,
    -2147418112,
    265121440,
    -2120971520,
    16384,
    98304,
];
const PINNED_I32_MONO: [i32; 8] = [0, 1073741824, 0, 0, 0, 0, -927925056, 57344];

fn pow2(exponent: i32) -> f32 {
    f32::from_bits(((127 + exponent) as u32) << 23)
}

fn signal_plan(left: &[f32], right: &[f32]) -> RenderPlan {
    let pcm = common::stereo(left, right);
    common::plan(vec![common::bus(
        1,
        vec![common::whole(&pcm, 0)],
        [1.0, 1.0],
    )])
}

fn source_stream(left: &[f32], right: &[f32]) -> Vec<f32> {
    common::render(signal_plan(left, right), left.len(), 480)
}

fn mixed_signal(frames: usize) -> (Vec<f32>, Vec<f32>) {
    let scaled = |seed| -> Vec<f32> {
        common::noise(frames, seed)
            .iter()
            .map(|x| x * 0.9)
            .collect()
    };
    let (mut left, mut right) = (scaled(21), scaled(22));
    let specials = [
        (1.0, -1.0),
        (-1.0, 1.0),
        (0.0, 0.0),
        (0.5, -0.5),
        (1e-30, -1e-30),
        (3.0 * pow2(-16), 5.0 * pow2(-16)),
        (pow2(-17), -pow2(-17)),
        (1e-40, -1e-40),
        (32767.0 / 32768.0, -32767.0 / 32768.0),
        (pow2(-32), -3.0 * pow2(-32)),
        (1.0, 1.0),
        (-1.0, -1.0),
    ];
    for (index, (l, r)) in specials.into_iter().enumerate() {
        left[10 + index] = l;
        right[10 + index] = r;
    }
    (left, right)
}

struct Output<T> {
    samples: Vec<T>,
    telemetry: Arc<Telemetry>,
}

fn pump_output<T: DeviceSample>(
    plan: RenderPlan,
    config: PumpConfig,
    script: &[Callback],
    poison: T,
) -> Output<T> {
    let (mut engine, mut pump) = pump_on(plan, config, Arc::new(ManualClock::new(0)));
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let samples = render_all(&mut pump, usize::from(config.channels), script, poison);
    Output { samples, telemetry }
}

fn expected_stream<T: Copy>(
    clamped: &[f32],
    script: &[Callback],
    zero: T,
    map: impl Fn(&[f32], u64) -> Vec<T>,
) -> Vec<T> {
    let mut expected = Vec::new();
    let mut at = 0;
    for callback in script {
        expected.extend(map(&clamped[at * 2..(at + callback.frames) * 2], at as u64));
        expected.extend(std::iter::repeat(zero).take(callback.extra));
        at += callback.frames;
    }
    expected
}

fn splits(frames: usize) -> Vec<(&'static str, Vec<Callback>)> {
    vec![
        ("one callback", vec![Callback::frames(frames)]),
        ("single frames", cycle(&[1], frames)),
        ("63, 480, 1, 1000", cycle(&[63, 480, 1, 1_000], frames)),
        ("481", cycle(&[481], frames)),
    ]
}

#[test]
fn the_integer_oracle_rounds_ties_to_even_clamps_and_keeps_the_sign_of_a_vanishing_remainder() {
    let half = 1_i64 << 31;
    assert_eq!(i16_code(0.0, 0), 0);
    assert_eq!(i16_code(0.0, half), 0);
    assert_eq!(i16_code(0.0, half + 1), 1);
    assert_eq!(i16_code(0.0, -half), 0);
    assert_eq!(i16_code(0.0, -half - 1), -1);
    assert_eq!(i16_code(pow2(-16), 0), 0);
    assert_eq!(i16_code(pow2(-16), 1), 1);
    assert_eq!(i16_code(pow2(-16), -1), 0);
    assert_eq!(i16_code(3.0 * pow2(-16), 0), 2);
    assert_eq!(i16_code(5.0 * pow2(-16), 0), 2);
    assert_eq!(i16_code(-3.0 * pow2(-16), 0), -2);
    assert_eq!(i16_code(-5.0 * pow2(-16), 0), -2);
    assert_eq!(i16_code(1.0, 0), 32_767);
    assert_eq!(i16_code(-1.0, 0), -32_768);
    assert_eq!(i16_code(-1.0, half + 1), -32_767);
    assert_eq!(i16_code(1e-40, half), 1);
    assert_eq!(i16_code(-1e-40, half), 0);
    assert_eq!(i16_code(1e-40, -half), 0);
    assert_eq!(i16_code(-1e-40, -half), -1);
    assert_eq!(exact_code(0.75, 15, 0), 24_576);
    let ties: Vec<i32> = [1.0, 3.0, 5.0, 7.0, -1.0, -3.0, -5.0, -7.0]
        .iter()
        .map(|k| i32_code(k * pow2(-32)))
        .collect();
    assert_eq!(ties, [0, 2, 2, 4, 0, -2, -2, -4]);
    assert_eq!(i32_code(1.0), i32::MAX);
    assert_eq!(i32_code(-1.0), i32::MIN);
    assert_eq!(i32_code(0.5), 1 << 30);
}

#[test]
fn the_dither_oracle_matches_vectors_from_an_independent_python_program() {
    let pinned: [(u64, i64); 8] = [
        (0, 2_052_466_308),
        (1, -325_129_741),
        (2, -699_115_130),
        (3, 2_814_060_152),
        (47, 1_208_500_860),
        (12_345, 2_758_844_400),
        ((1 << 40) + 3, -1_321_296_977),
        (24_577, -3_597_675_808),
    ];
    for (counter, numerator) in pinned {
        assert_eq!(tpdf_numerator(counter), numerator, "counter {counter}");
    }
}

#[test]
fn i16_output_equals_codes_computed_by_an_independent_python_program() {
    let (left, right): (Vec<f32>, Vec<f32>) = PINNED_FRAMES.iter().copied().unzip();
    for script in [vec![Callback::frames(8)], cycle(&[1], 8), cycle(&[3], 8)] {
        for stage_frames in [1, 3, 4096] {
            let config = PumpConfig {
                stage_frames,
                ..PumpConfig::new(DeviceFormat::I16, 2)
            };
            let output = pump_output(signal_plan(&left, &right), config, &script, 4_321_i16);
            assert_eq!(
                output.samples, PINNED_I16_STEREO,
                "stereo, stage {stage_frames}"
            );
            let config = PumpConfig {
                stage_frames,
                ..PumpConfig::new(DeviceFormat::I16, 1)
            };
            let output = pump_output(signal_plan(&left, &right), config, &script, 4_321_i16);
            assert_eq!(
                output.samples, PINNED_I16_MONO,
                "mono, stage {stage_frames}"
            );
            let config = PumpConfig {
                stage_frames,
                ..PumpConfig::new(DeviceFormat::I16, 6)
            };
            let output = pump_output(signal_plan(&left, &right), config, &script, 4_321_i16);
            for (frame, codes) in output.samples.chunks_exact(6).enumerate() {
                assert_eq!(codes[..2], PINNED_I16_SIX[frame * 2..frame * 2 + 2]);
                assert_eq!(codes[2..], [0; 4]);
            }
        }
    }
}

#[test]
fn i32_output_equals_codes_computed_by_an_independent_python_program() {
    let (left, right): (Vec<f32>, Vec<f32>) = PINNED_FRAMES.iter().copied().unzip();
    let config = PumpConfig::new(DeviceFormat::I32, 2);
    let output = pump_output(
        signal_plan(&left, &right),
        config,
        &[Callback::frames(8)],
        77_i32,
    );
    assert_eq!(output.samples, PINNED_I32_STEREO);
    let config = PumpConfig::new(DeviceFormat::I32, 1);
    let output = pump_output(
        signal_plan(&left, &right),
        config,
        &[Callback::frames(8)],
        77_i32,
    );
    assert_eq!(output.samples, PINNED_I32_MONO);
    let ties: Vec<f32> = [1.0, 3.0, 5.0, 7.0, -1.0, -3.0, -5.0, -7.0]
        .iter()
        .map(|k| k * pow2(-32))
        .collect();
    let output = pump_output(
        signal_plan(&ties, &ties),
        PumpConfig::new(DeviceFormat::I32, 1),
        &[Callback::frames(8)],
        77_i32,
    );
    assert_eq!(output.samples, [0, 2, 2, 4, 0, -2, -2, -4]);
}

#[test]
fn i16_output_equals_the_exact_oracle_for_every_channel_count_stage_size_and_callback_split() {
    let (left, right) = mixed_signal(FRAMES);
    let clamped = clamp_oracle(&source_stream(&left, &right));
    for channels in [1_u16, 2, 6] {
        for stage_frames in [1, 7, 100, 4_096] {
            for (name, script) in splits(FRAMES) {
                let config = PumpConfig {
                    stage_frames,
                    ..PumpConfig::new(DeviceFormat::I16, channels)
                };
                let output = pump_output(signal_plan(&left, &right), config, &script, 12_345_i16);
                let expected = expected_stream(&clamped, &script, 0, |part, first| {
                    map_i16(part, usize::from(channels), first)
                });
                assert_same(
                    &format!("{channels} channels, stage {stage_frames}, {name}"),
                    &expected,
                    &output.samples,
                );
            }
        }
    }
}

#[test]
fn i16_output_matches_the_wav_writer_bytes_for_the_same_samples_and_dither_indices() {
    let (left, right) = mixed_signal(FRAMES);
    let clamped = clamp_oracle(&source_stream(&left, &right));
    for channels in [1_u16, 2, 6] {
        let config = PumpConfig {
            stage_frames: 256,
            ..PumpConfig::new(DeviceFormat::I16, channels)
        };
        let script = cycle(&[480, 481, 479, 1, 700], FRAMES);
        let output = pump_output(signal_plan(&left, &right), config, &script, 1_i16);
        let written = wav_codes(
            &map_f32(&clamped, usize::from(channels)),
            channels,
            common::RATE,
        );
        let width = usize::from(channels);
        assert_eq!(output.samples.len(), written.len());
        for (frame, (device, file)) in output
            .samples
            .chunks_exact(width)
            .zip(written.chunks_exact(width))
            .enumerate()
        {
            let live = width.min(2);
            assert_eq!(
                device[..live],
                file[..live],
                "frame {frame}, {channels} channels"
            );
            assert!(
                device[live..].iter().all(|code| *code == 0),
                "frame {frame}"
            );
        }
    }
}

#[test]
fn i32_output_equals_the_exact_oracle_for_every_channel_count_and_callback_split() {
    let (left, right) = mixed_signal(FRAMES);
    let clamped = clamp_oracle(&source_stream(&left, &right));
    for channels in [1_u16, 2, 6] {
        for (name, script) in splits(FRAMES) {
            let config = PumpConfig {
                stage_frames: 100,
                ..PumpConfig::new(DeviceFormat::I32, channels)
            };
            let output = pump_output(signal_plan(&left, &right), config, &script, 99_i32);
            let expected = expected_stream(&clamped, &script, 0, |part, _| {
                map_i32(part, usize::from(channels))
            });
            assert_same(
                &format!("{channels} channels, {name}"),
                &expected,
                &output.samples,
            );
        }
    }
}

#[test]
fn i32_codes_are_the_24_bit_wav_writer_codes_shifted_left_on_the_24_bit_grid() {
    let grid = 1 << 23;
    let mut ks: Vec<i32> = vec![-grid, grid, 0, 1, -1, grid - 1, 1 - grid];
    let mut seed = common::Rng::new(5);
    ks.extend((0..993).map(|_| seed.below(2 * grid as usize + 1) as i32 - grid));
    let left: Vec<f32> = ks.iter().map(|&k| k as f32 / grid as f32).collect();
    let right: Vec<f32> = ks.iter().rev().map(|&k| k as f32 / grid as f32).collect();
    let clamped = clamp_oracle(&source_stream(&left, &right));
    assert_eq!(clamped.len(), 2 * ks.len());
    let config = PumpConfig::new(DeviceFormat::I32, 2);
    let output = pump_output(
        signal_plan(&left, &right),
        config,
        &[Callback::frames(ks.len())],
        5_i32,
    );
    let written = wav_codes_24(&clamped, 2, common::RATE);
    assert_eq!(written.len(), output.samples.len());
    for (index, (device, file)) in output.samples.iter().zip(&written).enumerate() {
        assert_eq!(device >> 8, *file, "sample {index}");
        if clamped[index].abs() < 1.0 {
            assert_eq!(device & 0xFF, 0, "sample {index}");
        }
    }
}

#[test]
fn a_dithered_value_that_lands_exactly_on_half_a_code_rounds_to_even_in_both_directions() {
    let mut ties = Vec::new();
    for counter in 0..20_000_u64 {
        let numerator = tpdf_numerator(counter);
        if numerator > 0 && numerator < (1 << 31) && numerator % 512 == 0 {
            ties.push((counter, (numerator / 512) as u32));
        }
    }
    assert!(ties.len() >= 8, "only {} candidate counters", ties.len());
    let frames = 10_001;
    let (mut left, mut right) = (vec![0.0_f32; frames], vec![0.0_f32; frames]);
    let mut at = Vec::new();
    for (index, &(counter, steps)) in ties.iter().take(8).enumerate() {
        let (frame, side) = ((counter / 2) as usize, counter % 2);
        let value = if index % 2 == 0 {
            ((1_u32 << 22) - steps) as f32 * pow2(-38)
        } else {
            -(((1_u32 << 22) + steps) as f32) * pow2(-38)
        };
        let half = value * 32_768.0 + tpdf_numerator(counter) as f32 / 4_294_967_296.0;
        assert_eq!(half.abs(), 0.5, "counter {counter}");
        if side == 0 {
            left[frame] = value;
        } else {
            right[frame] = value;
        }
        at.push(counter as usize);
    }
    let output = pump_output(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::I16, 2),
        &[Callback::frames(frames)],
        5_i16,
    );
    for counter in at {
        assert_eq!(output.samples[counter], 0, "counter {counter}");
    }
    let clamped = clamp_oracle(&source_stream(&left, &right));
    assert_eq!(output.samples, map_i16(&clamped, 2, 0));
}

#[test]
fn full_scale_maps_to_the_extreme_codes() {
    let left = vec![1.0_f32; 5_000];
    let right = vec![-1.0_f32; 5_000];
    let config = PumpConfig::new(DeviceFormat::I32, 2);
    let wide = pump_output(
        signal_plan(&left, &right),
        config,
        &[Callback::frames(5_000)],
        0_i32,
    );
    assert!(wide
        .samples
        .chunks_exact(2)
        .all(|frame| frame == [i32::MAX, i32::MIN]));
    let half = vec![0.5_f32; 4];
    let negative_half = vec![-0.5_f32; 4];
    let wide = pump_output(
        signal_plan(&half, &negative_half),
        config,
        &[Callback::frames(4)],
        0_i32,
    );
    assert_eq!(
        wide.samples,
        [
            1 << 30,
            -(1 << 30),
            1 << 30,
            -(1 << 30),
            1 << 30,
            -(1 << 30),
            1 << 30,
            -(1 << 30)
        ]
    );

    let config = PumpConfig::new(DeviceFormat::I16, 2);
    let dithered = pump_output(
        signal_plan(&left, &right),
        config,
        &[Callback::frames(5_000)],
        0_i16,
    );
    let lows = dithered.samples.chunks_exact(2).map(|frame| frame[1]);
    assert!(dithered
        .samples
        .chunks_exact(2)
        .all(|frame| frame[0] == 32_767));
    assert!(lows.clone().all(|code| code == -32_768 || code == -32_767));
    assert!(lows.clone().any(|code| code == -32_768));
    assert!(lows.clone().any(|code| code == -32_767));
    for (frame, code) in lows.enumerate() {
        assert_eq!(code, i16_code(-1.0, tpdf_numerator(frame as u64 * 2 + 1)));
    }
}

#[test]
fn f32_output_maps_channels_by_the_documented_rules_and_never_holds_a_negative_zero() {
    let (left, right) = mixed_signal(FRAMES);
    let clamped = clamp_oracle(&source_stream(&left, &right));
    for channels in [1_u16, 2, 3, 6, 8] {
        for (name, script) in splits(FRAMES) {
            let config = PumpConfig {
                stage_frames: 128,
                ..PumpConfig::new(DeviceFormat::F32, channels)
            };
            let output = pump_output(signal_plan(&left, &right), config, &script, 0.777_f32);
            let expected = expected_stream(&clamped, &script, 0.0_f32, |part, _| {
                map_f32(part, usize::from(channels))
            });
            assert_same(
                &format!("{channels} channels, {name}"),
                &common::bits(&expected),
                &common::bits(&output.samples),
            );
            assert!(
                output.samples.iter().all(|x| x.to_bits() != 0x8000_0000),
                "{channels} channels, {name}: negative zero"
            );
        }
    }
    let hand = pump_output(
        signal_plan(&[0.5, 1.0, 1.0, 0.3], &[-0.25, 1.0, -1.0, 0.3]),
        PumpConfig::new(DeviceFormat::F32, 1),
        &[Callback::frames(4)],
        9.0_f32,
    );
    assert_eq!(
        common::bits(&hand.samples),
        common::bits(&[0.125, 1.0, 0.0, 0.3])
    );
}

#[test]
fn a_sum_that_underflows_to_negative_zero_is_normalised_to_positive_zero() {
    let tiny = f32::from_bits(0x8000_0001);
    assert_eq!(((tiny + 0.0) * 0.5).to_bits(), 0x8000_0000);
    let left = [tiny, 0.0, tiny];
    let right = [0.0, tiny, 0.0];
    let output = pump_output(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::F32, 1),
        &[Callback::frames(3)],
        1.0_f32,
    );
    assert_eq!(common::bits(&output.samples), [0, 0, 0]);
    let output = pump_output(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::F32, 2),
        &[Callback::frames(3)],
        1.0_f32,
    );
    assert!(output.samples.iter().all(|x| x.to_bits() != 0x8000_0000));
}

fn exit_frames() -> (Vec<f32>, Vec<f32>) {
    let above = f32::from_bits(0x3F80_0001);
    let frames = [
        (2.0, 0.5),
        (0.5, -3.0),
        (1.5, -1.5),
        (1.0, -1.0),
        (above, 0.0),
        (0.0, -above),
        (0.999_999, -0.999_999),
        (f32::MAX, -f32::MAX),
        (0.0, 0.0),
        (-1.0, 1.0),
    ];
    frames.into_iter().unzip()
}

#[test]
fn values_beyond_full_scale_clamp_and_count_one_clipped_frame_each_in_every_format() {
    let (left, right) = exit_frames();
    let source = source_stream(&left, &right);
    let clamped = clamp_oracle(&source);
    assert_eq!(clipped_frames(&source), 6);
    let script = [Callback::frames(left.len())];
    let formats = [
        (DeviceFormat::F32, 2_u16),
        (DeviceFormat::F32, 1),
        (DeviceFormat::F32, 6),
    ];
    for (format, channels) in formats {
        let config = PumpConfig::new(format, channels);
        let output = pump_output(signal_plan(&left, &right), config, &script, 0.5_f32);
        let expected = map_f32(&clamped, usize::from(channels));
        assert_eq!(
            common::bits(&output.samples),
            common::bits(&expected),
            "{channels}"
        );
        assert_eq!(output.telemetry.clipped(), 6, "{channels}");
        assert_eq!(output.telemetry.take_peaks(), [1.0, 1.0]);
    }
    let output = pump_output(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::I16, 2),
        &script,
        5_i16,
    );
    assert_eq!(output.telemetry.clipped(), 6);
    let output = pump_output(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::I32, 2),
        &script,
        5_i32,
    );
    assert_eq!(output.telemetry.clipped(), 6);
    assert_eq!(output.samples[2 * 3..2 * 3 + 2], [i32::MAX, i32::MIN]);
}

#[test]
fn exactly_full_scale_is_not_clipped_and_the_next_float_is() {
    let above = f32::from_bits(0x3F80_0001);
    for (left, right, clipped) in [
        (1.0, -1.0, 0),
        (-1.0, 1.0, 0),
        (above, 0.0, 1),
        (0.0, above, 1),
        (-above, above, 1),
    ] {
        let output = pump_output(
            signal_plan(&[left], &[right]),
            PumpConfig::new(DeviceFormat::F32, 2),
            &[Callback::frames(1)],
            0.0_f32,
        );
        assert_eq!(output.telemetry.clipped(), clipped, "{left} {right}");
        assert!(output.samples.iter().all(|x| x.abs() <= 1.0));
    }
}

#[test]
fn below_full_scale_the_f32_stereo_output_is_the_processor_output_bit_for_bit() {
    let (left, right) = mixed_signal(FRAMES);
    let source = source_stream(&left, &right);
    let output = pump_output(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::F32, 2),
        &cycle(&[480, 481, 479, 1, 2048], FRAMES),
        0.25_f32,
    );
    assert_eq!(common::bits(&output.samples), common::bits(&source));
    assert_eq!(output.telemetry.clipped(), 0);
}

#[test]
fn peaks_are_the_largest_clamped_magnitude_per_side_and_read_as_zero_afterwards() {
    let left = [0.1, -0.75, 0.3, 4.0, 0.0];
    let right = [0.2, 0.25, -0.1, -0.5, 0.0];
    let (mut engine, mut pump) = pump_on(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    assert_eq!(telemetry.take_peaks(), [0.0, 0.0]);
    let mut first = [0.0_f32; 4];
    pump.render(&mut first);
    assert_eq!(telemetry.take_peaks(), [0.75, 0.25]);
    assert_eq!(telemetry.take_peaks(), [0.0, 0.0]);
    let mut second = [0.0_f32; 4];
    pump.render(&mut second);
    assert_eq!(telemetry.take_peaks(), [1.0, 0.5]);
    let mut quiet = [0.0_f32; 2];
    pump.render(&mut quiet);
    assert_eq!(telemetry.take_peaks(), [0.0, 0.0]);
    assert_eq!(telemetry.clipped(), 1);
}

#[test]
fn peaks_keep_the_maximum_over_several_callbacks_until_they_are_read() {
    let left: Vec<f32> = (0..40).map(|n| if n == 5 { 0.6 } else { 0.01 }).collect();
    let right: Vec<f32> = (0..40).map(|n| if n == 30 { -0.9 } else { 0.02 }).collect();
    let (mut engine, mut pump) = pump_on(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::I16, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    for _ in 0..4 {
        let mut block = [0_i16; 20];
        pump.render(&mut block);
    }
    assert_eq!(telemetry.take_peaks(), [0.6, 0.9]);
    assert_eq!(telemetry.take_peaks(), [0.0, 0.0]);
}

#[test]
fn a_ragged_buffer_renders_whole_frames_and_ends_in_positive_zero_in_every_format() {
    let (left, right) = mixed_signal(FRAMES);
    let clamped = clamp_oracle(&source_stream(&left, &right));
    for channels in [2_u16, 3, 6] {
        let script: Vec<Callback> = (0..channels as usize)
            .map(|extra| Callback::ragged(37 + extra, extra))
            .chain([Callback::ragged(1, 1), Callback::ragged(5_000 / 4, 1)])
            .collect();
        let total: usize = script.iter().map(|callback| callback.frames).sum();
        assert!(total < FRAMES);
        let config = PumpConfig {
            stage_frames: 16,
            ..PumpConfig::new(DeviceFormat::F32, channels)
        };
        let output = pump_output(signal_plan(&left, &right), config, &script, 0.777_f32);
        let expected = expected_stream(&clamped, &script, 0.0_f32, |part, _| {
            map_f32(part, usize::from(channels))
        });
        assert_same(
            &format!("f32, {channels}"),
            &common::bits(&expected),
            &common::bits(&output.samples),
        );
        assert_eq!(output.telemetry.frames() as usize, total);
        let config = PumpConfig {
            stage_frames: 16,
            ..PumpConfig::new(DeviceFormat::I16, channels)
        };
        let output = pump_output(signal_plan(&left, &right), config, &script, 4_321_i16);
        let expected = expected_stream(&clamped, &script, 0, |part, first| {
            map_i16(part, usize::from(channels), first)
        });
        assert_same(&format!("i16, {channels}"), &expected, &output.samples);
        let config = PumpConfig {
            stage_frames: 16,
            ..PumpConfig::new(DeviceFormat::I32, channels)
        };
        let output = pump_output(signal_plan(&left, &right), config, &script, 4_321_i32);
        let expected = expected_stream(&clamped, &script, 0, |part, _| {
            map_i32(part, usize::from(channels))
        });
        assert_same(&format!("i32, {channels}"), &expected, &output.samples);
    }
}

#[test]
fn an_odd_stereo_buffer_leaves_the_last_sample_at_positive_zero_and_the_playhead_on_whole_frames() {
    let (left, right) = mixed_signal(100);
    let (mut engine, mut pump) = pump_on(
        signal_plan(&left, &right),
        PumpConfig::new(DeviceFormat::F32, 2),
        Arc::new(ManualClock::new(0)),
    );
    engine.play().unwrap();
    let telemetry = pump.telemetry();
    let mut buffer = [0.3_f32; 21];
    pump.render(&mut buffer);
    assert_eq!(buffer[20].to_bits(), 0);
    assert_eq!(telemetry.position(), 10);
    assert_eq!(telemetry.frames(), 10);
    let mut next = [0.3_f32; 4];
    pump.render(&mut next);
    assert_eq!(telemetry.position(), 12);
}

#[test]
fn non_finite_samples_from_a_synthetic_asset_never_reach_the_device_in_any_format() {
    const RATE: u32 = 48_000;
    let frames = 600_usize;
    let mut samples = Vec::with_capacity(frames * 2);
    for index in 0..frames {
        let wave = 0.4 * ((index as f32) * 0.05).sin();
        samples.extend([wave, 0.3 * wave]);
    }
    samples[2 * 10] = f32::NAN;
    samples[2 * 20 + 1] = f32::INFINITY;
    samples[2 * 30] = f32::NEG_INFINITY;
    samples[2 * 40 + 1] = f32::NAN;
    let mut studio = Studio::new();
    let hash = "cd".repeat(32);
    let asset = studio.record("poisoned.wav", hash.clone(), 2, RATE, frames as i64);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, frames as i64);
    let mut store = AssetStore::new(PathBuf::from("/nonexistent-media-folder"), BUDGET);
    store.insert_synthetic(&hash, RATE, Pcm::new(2, samples.clone().into()).unwrap());
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    let build = || {
        compile(&studio.project, &store, &ModuleRegistry::builtin(), RATE)
            .unwrap()
            .plan
    };
    let reference = common::render(build(), frames, 128);
    assert!(reference.iter().all(|x| x.is_finite()));
    for position in [2 * 10, 2 * 20 + 1, 2 * 30, 2 * 40 + 1] {
        assert_eq!(reference[position].to_bits(), 0, "sample {position}");
    }
    let script = [Callback::frames(frames)];
    for (format, channels) in [(DeviceFormat::F32, 2_u16), (DeviceFormat::F32, 1)] {
        let output = pump_output(build(), PumpConfig::new(format, channels), &script, 0.5_f32);
        assert!(output
            .samples
            .iter()
            .all(|x| x.is_finite() && x.abs() <= 1.0));
        assert_eq!(output.telemetry.clipped(), 0);
        if channels == 2 {
            assert_eq!(common::bits(&output.samples), common::bits(&reference));
        }
    }
    let output = pump_output(
        build(),
        PumpConfig::new(DeviceFormat::I16, 2),
        &script,
        7_i16,
    );
    assert_eq!(
        output.samples[2 * 10],
        i16_code(0.0, tpdf_numerator(2 * 10))
    );
    let output = pump_output(
        build(),
        PumpConfig::new(DeviceFormat::I32, 2),
        &script,
        7_i32,
    );
    assert_eq!(output.samples[2 * 10], 0);
    assert_eq!(output.samples[2 * 20 + 1], 0);
    let _ = Engine::new;
    let _: Option<Pump> = None;
}
