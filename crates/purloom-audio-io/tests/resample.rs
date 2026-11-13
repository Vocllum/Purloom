mod common;

use common::{sine, Encoding, WavBuilder};
use purloom_audio_io::{resample_channels, resample_to_rate, resampled_frames, Error, WavReader};

const TARGET_RATE: u32 = 48_000;

fn resample_at(bytes: &[u8], target_rate: u32) -> (u64, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let mut out = Vec::new();
    let frames = resample_to_rate(&mut reader, target_rate, |chunk| {
        out.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    (frames, out)
}

#[test]
fn input_at_the_target_rate_passes_through_bit_exact() {
    for rate in [TARGET_RATE, 44_100, 96_000, 8_000, 192_000] {
        let samples = sine(10_007, 2, rate, 440.0, 0.8);
        let bytes = WavBuilder::new(2, rate, Encoding::Float32).build(&samples);
        let (frames, out) = resample_at(&bytes, rate);
        assert_eq!(frames, 10_007);
        let expected: Vec<f32> = samples.iter().map(|&value| value as f32).collect();
        assert_eq!(out, expected, "{rate} Hz");
    }
}

#[test]
fn resampled_frames_is_the_exact_ratio_rounded_up() {
    assert_eq!(resampled_frames(0, 44_100, 48_000), 0);
    assert_eq!(resampled_frames(1, 44_100, 48_000), 2);
    assert_eq!(resampled_frames(44_100, 44_100, 48_000), 48_000);
    assert_eq!(resampled_frames(44_101, 44_100, 48_000), 48_002);
    assert_eq!(resampled_frames(48_000, 48_000, 44_100), 44_100);
    assert_eq!(resampled_frames(48_001, 48_000, 44_100), 44_101);
    assert_eq!(resampled_frames(3, 8_000, 192_000), 72);
    assert_eq!(resampled_frames(123_457, 192_000, 8_000), 5_145);
    assert_eq!(resampled_frames(7, 96_000, 96_000), 7);
    assert_eq!(resampled_frames(u64::MAX, 8_000, 192_000), u64::MAX);
    assert_eq!(
        resampled_frames(u64::MAX, 192_000, 8_000),
        u64::MAX.div_ceil(24)
    );
}

#[test]
fn a_zero_target_rate_is_an_error_and_not_a_panic() {
    let bytes = WavBuilder::new(1, 44_100, Encoding::Int16).build(&[0.0; 16]);
    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    assert!(matches!(
        resample_to_rate(&mut reader, 0, |_| Ok(())),
        Err(Error::Resample(_))
    ));
}

#[test]
fn output_length_is_within_one_frame_of_the_exact_ratio() {
    for target in [44_100, TARGET_RATE, 96_000, 192_000] {
        for (rate, source_frames) in [
            (44_100, 0),
            (44_100, 1),
            (44_100, 1_000),
            (44_100, 44_100),
            (44_100, 44_101),
            (22_050, 123_457),
            (96_000, 99_999),
            (8_000, 3),
        ] {
            let bytes = WavBuilder::new(1, rate, Encoding::Int16).build(&vec![0.0; source_frames]);
            let (frames, out) = resample_at(&bytes, target);
            let exact = source_frames as f64 * f64::from(target) / f64::from(rate);
            assert!(
                (frames as f64 - exact).abs() < 1.0,
                "{rate} Hz to {target} Hz, {source_frames} frames: got {frames}, exact {exact}"
            );
            assert_eq!(frames, resampled_frames(source_frames as u64, rate, target));
            assert_eq!(out.len() as u64, frames);
        }
    }
}

fn assert_tracks_reference_sine_at(rate: u32, target: u32, channels: u16) {
    let source_frames = rate as usize * 2;
    let samples = sine(source_frames, channels, rate, 1_000.0, 0.5);
    let bytes = WavBuilder::new(channels, rate, Encoding::Float32).build(&samples);
    let (frames, out) = resample_at(&bytes, target);
    let expected = sine(frames as usize, channels, target, 1_000.0, 0.5);
    let channel_count = usize::from(channels);
    let middle = (frames as usize / 10)..(frames as usize * 9 / 10);
    let mut worst = 0.0f64;
    for frame in middle {
        for channel in 0..channel_count {
            let index = frame * channel_count + channel;
            worst = worst.max((f64::from(out[index]) - expected[index]).abs());
        }
    }
    assert!(
        worst < 2e-3,
        "{rate} Hz to {target} Hz x{channels}: worst deviation {worst}"
    );
}

fn assert_tracks_reference_sine(rate: u32, channels: u16) {
    assert_tracks_reference_sine_at(rate, TARGET_RATE, channels);
}

#[test]
fn upsampled_sine_keeps_frequency_amplitude_phase_and_channel_order() {
    assert_tracks_reference_sine(44_100, 2);
}

#[test]
fn downsampled_sine_keeps_frequency_amplitude_phase_and_channel_order() {
    assert_tracks_reference_sine(96_000, 2);
}

#[test]
fn mono_low_rate_sine_is_aligned() {
    assert_tracks_reference_sine(22_050, 1);
}

#[test]
fn power_of_two_rate_with_odd_output_block_is_aligned() {
    assert_tracks_reference_sine(32_768, 1);
}

#[test]
fn every_supported_target_rate_keeps_frequency_amplitude_and_phase() {
    for (rate, target, channels) in [
        (48_000, 44_100, 2),
        (44_100, 96_000, 1),
        (96_000, 44_100, 2),
        (192_000, 48_000, 1),
        (22_050, 192_000, 2),
        (44_100, 8_000, 1),
        (8_000, 44_100, 1),
        (88_200, 96_000, 2),
    ] {
        assert_tracks_reference_sine_at(rate, target, channels);
    }
}

#[test]
fn short_impulse_lands_on_its_target_rate_frame() {
    for target in [44_100, TARGET_RATE, 96_000] {
        for rate in [8_000, 22_050, 32_768, 44_100, 96_000, 192_000] {
            let source_frames = rate as usize / 50;
            let impulse_at = (rate as usize * 7).div_ceil(1_000);
            let mut samples = vec![0.0; source_frames];
            samples[impulse_at] = 1.0;
            let bytes = WavBuilder::new(1, rate, Encoding::Float32).build(&samples);
            let (frames, out) = resample_at(&bytes, target);
            let peak = out
                .iter()
                .enumerate()
                .max_by(|left, right| left.1.abs().total_cmp(&right.1.abs()))
                .unwrap()
                .0;
            let expected = impulse_at as f64 * f64::from(target) / f64::from(rate);
            assert!(
                (peak as f64 - expected).abs() <= 1.0,
                "{rate} Hz to {target} Hz: impulse at output frame {peak}, expected {expected} of {frames}"
            );
        }
    }
}

const ALIGNMENT_RATES: [u32; 17] = [
    8_000, 8_001, 11_025, 22_050, 25_000, 28_000, 32_000, 32_768, 44_056, 44_100, 47_250, 50_000,
    50_400, 88_200, 96_000, 176_400, 192_000,
];
const PULSE_CENTRES_SECONDS: [f64; 2] = [0.006_013, 0.100_031];
const PULSE_SIGMA_SECONDS: f64 = 250e-6;
const PULSE_FILE_SECONDS: f64 = 0.2;
const MAX_OFFSET_FRAMES: f64 = 0.05;
const MAX_GAIN_ERROR: f64 = 5e-3;

struct PulseMeasurement {
    offset_frames: f64,
    gain: f64,
}

fn measure_pulse(rate: u32, target: u32, centre_seconds: f64) -> PulseMeasurement {
    let rate_hz = f64::from(rate);
    let source_frames = (rate_hz * PULSE_FILE_SECONDS).ceil() as usize;
    let centre = centre_seconds * rate_hz;
    let sigma = PULSE_SIGMA_SECONDS * rate_hz;
    let samples: Vec<f64> = (0..source_frames)
        .map(|frame| {
            let distance = (frame as f64 - centre) / sigma;
            (-0.5 * distance * distance).exp()
        })
        .collect();
    let bytes = WavBuilder::new(1, rate, Encoding::Float32).build(&samples);
    let (_, out) = resample_at(&bytes, target);

    let target_rate = f64::from(target);
    let source_mass: f64 = samples.iter().sum();
    let mass: f64 = out.iter().map(|&value| f64::from(value)).sum();
    let moment: f64 = out
        .iter()
        .enumerate()
        .map(|(frame, &value)| frame as f64 * f64::from(value))
        .sum();
    PulseMeasurement {
        offset_frames: moment / mass - centre_seconds * target_rate,
        gain: mass / source_mass * rate_hz / target_rate,
    }
}

#[test]
fn pulse_centroid_lands_on_its_exact_target_rate_position_at_sub_frame_precision() {
    let mut wrong = Vec::new();
    for target in [TARGET_RATE, 44_100, 96_000] {
        for rate in ALIGNMENT_RATES {
            for centre in PULSE_CENTRES_SECONDS {
                let measured = measure_pulse(rate, target, centre);
                if measured.offset_frames.abs() > MAX_OFFSET_FRAMES
                    || (measured.gain - 1.0).abs() > MAX_GAIN_ERROR
                {
                    wrong.push(format!(
                        "{rate} Hz to {target} Hz, pulse at {centre} s: offset {:+.4} frames, gain {:.5}",
                        measured.offset_frames, measured.gain
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "pulse misplaced or mis-scaled:\n{}",
        wrong.join("\n")
    );
}

fn float_file(rate: u32, samples: &[f64]) -> Vec<u8> {
    WavBuilder::new(1, rate, Encoding::Float32).build(samples)
}

fn bit_patterns(samples: &[f32]) -> Vec<u32> {
    samples.iter().map(|sample| sample.to_bits()).collect()
}

#[test]
fn non_finite_input_resamples_as_silence_and_never_panics() {
    let clean = sine(4_000, 1, 44_100, 441.0, 0.5);
    let mut hostile = clean.clone();
    let mut zeroed = clean;
    for (frame, value) in [
        (10, f64::NAN),
        (1_500, f64::INFINITY),
        (3_999, f64::NEG_INFINITY),
    ] {
        hostile[frame] = value;
        zeroed[frame] = 0.0;
    }
    let (frames, out) = resample_at(&float_file(44_100, &hostile), TARGET_RATE);
    let (_, expected) = resample_at(&float_file(44_100, &zeroed), TARGET_RATE);
    assert_eq!(frames, resampled_frames(4_000, 44_100, TARGET_RATE));
    assert_eq!(bit_patterns(&out), bit_patterns(&expected));
}

#[test]
fn enormous_input_is_limited_before_the_fft_instead_of_overflowing_it() {
    for (rate, target) in [(44_100, 48_000), (22_050, 192_000), (192_000, 8_000)] {
        let loud: Vec<f64> = (0..3_000)
            .map(|frame| if frame % 2 == 0 { 3.0e38 } else { -3.0e38 })
            .collect();
        let limited: Vec<f64> = loud.iter().map(|value| value.signum() * 1.0e30).collect();
        let (frames, out) = resample_at(&float_file(rate, &loud), target);
        let (_, expected) = resample_at(&float_file(rate, &limited), target);
        assert_eq!(frames, resampled_frames(3_000, rate, target));
        assert!(out.iter().all(|sample| sample.is_finite()), "{rate} Hz");
        assert_eq!(bit_patterns(&out), bit_patterns(&expected), "{rate} Hz");
    }
}

#[test]
fn input_at_the_target_rate_keeps_enormous_values_untouched() {
    let samples = [3.0e38, -3.0e38, 1.0e31, 0.5];
    let (_, out) = resample_at(&float_file(TARGET_RATE, &samples), TARGET_RATE);
    let expected: Vec<f32> = samples.iter().map(|&value| value as f32).collect();
    assert_eq!(bit_patterns(&out), bit_patterns(&expected));
}

fn keep_first(bytes: &[u8], target_rate: u32, keep: u16) -> (u64, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let mut out = Vec::new();
    let frames = resample_channels(&mut reader, target_rate, keep, |chunk| {
        out.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    (frames, out)
}

#[test]
fn keeping_the_first_channels_equals_those_channels_of_the_full_path_bit_for_bit() {
    for (rate, channels, keep) in [
        (44_100, 16, 2),
        (96_000, 5, 2),
        (44_100, 3, 1),
        (48_000, 16, 2),
        (48_000, 3, 1),
        (44_100, 2, 2),
        (44_100, 1, 2),
    ] {
        let samples = sine(5_000, channels, rate, 440.0, 0.8);
        let bytes = WavBuilder::new(channels, rate, Encoding::Float32).build(&samples);
        let (frames, full) = resample_at(&bytes, TARGET_RATE);
        let (kept_frames, kept) = keep_first(&bytes, TARGET_RATE, keep);
        let width = usize::from(channels.min(keep));
        let expected: Vec<f32> = full
            .chunks_exact(usize::from(channels))
            .flat_map(|frame| frame[..width].iter().copied())
            .collect();
        assert_eq!(kept_frames, frames);
        assert_eq!(
            bit_patterns(&kept),
            bit_patterns(&expected),
            "{channels} channels at {rate} Hz, keep {keep}"
        );
    }
}

#[test]
fn keeping_no_channel_is_an_error_and_not_a_panic() {
    let bytes = WavBuilder::new(2, 44_100, Encoding::Int16).build(&[0.0; 16]);
    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    assert!(matches!(
        resample_channels(&mut reader, TARGET_RATE, 0, |_| Ok(())),
        Err(Error::Resample(_))
    ));
}
