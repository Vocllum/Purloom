mod common;

use common::{sine, Encoding, WavBuilder};
use purloom_audio_io::{project_frames, resample_to_project_rate, WavReader};
use purloom_core::SAMPLE_RATE;

fn resample(bytes: &[u8]) -> (u64, Vec<f32>) {
    let mut reader = WavReader::new(bytes).unwrap();
    let mut out = Vec::new();
    let frames = resample_to_project_rate(&mut reader, |chunk| {
        out.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    (frames, out)
}

#[test]
fn project_rate_input_passes_through_bit_exact() {
    let samples = sine(10_007, 2, 48_000, 440.0, 0.8);
    let bytes = WavBuilder::new(2, 48_000, Encoding::Float32).build(&samples);
    let (frames, out) = resample(&bytes);
    assert_eq!(frames, 10_007);
    let expected: Vec<f32> = samples.iter().map(|&value| value as f32).collect();
    assert_eq!(out, expected);
}

#[test]
fn output_length_is_within_one_frame_of_the_exact_ratio() {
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
        let (frames, out) = resample(&bytes);
        let exact = source_frames as f64 * 48_000.0 / f64::from(rate);
        assert!(
            (frames as f64 - exact).abs() < 1.0,
            "{rate} Hz, {source_frames} frames: got {frames}, exact {exact}"
        );
        assert_eq!(frames, project_frames(source_frames as u64, rate));
        assert_eq!(out.len() as u64, frames);
    }
}

fn assert_tracks_reference_sine(rate: u32, channels: u16) {
    let source_frames = rate as usize * 2;
    let samples = sine(source_frames, channels, rate, 1_000.0, 0.5);
    let bytes = WavBuilder::new(channels, rate, Encoding::Float32).build(&samples);
    let (frames, out) = resample(&bytes);
    let expected = sine(frames as usize, channels, 48_000, 1_000.0, 0.5);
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
        "{rate} Hz x{channels}: worst deviation {worst}"
    );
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
fn short_impulse_lands_on_its_project_rate_frame() {
    for rate in [8_000, 22_050, 32_768, 44_100, 96_000, 192_000] {
        let source_frames = rate as usize / 50;
        let impulse_at = (rate as usize * 7).div_ceil(1_000);
        let mut samples = vec![0.0; source_frames];
        samples[impulse_at] = 1.0;
        let bytes = WavBuilder::new(1, rate, Encoding::Float32).build(&samples);
        let (frames, out) = resample(&bytes);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|left, right| left.1.abs().total_cmp(&right.1.abs()))
            .unwrap()
            .0;
        let expected = impulse_at as f64 * 48_000.0 / f64::from(rate);
        assert!(
            (peak as f64 - expected).abs() <= 1.0,
            "{rate} Hz: impulse at output frame {peak}, expected {expected} of {frames}"
        );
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

fn measure_pulse(rate: u32, centre_seconds: f64) -> PulseMeasurement {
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
    let (_, out) = resample(&bytes);

    let project_rate = f64::from(SAMPLE_RATE);
    let source_mass: f64 = samples.iter().sum();
    let mass: f64 = out.iter().map(|&value| f64::from(value)).sum();
    let moment: f64 = out
        .iter()
        .enumerate()
        .map(|(frame, &value)| frame as f64 * f64::from(value))
        .sum();
    PulseMeasurement {
        offset_frames: moment / mass - centre_seconds * project_rate,
        gain: mass / source_mass * rate_hz / project_rate,
    }
}

#[test]
fn pulse_centroid_lands_on_its_exact_project_rate_position_at_sub_frame_precision() {
    let mut wrong = Vec::new();
    for rate in ALIGNMENT_RATES {
        for centre in PULSE_CENTRES_SECONDS {
            let measured = measure_pulse(rate, centre);
            if measured.offset_frames.abs() > MAX_OFFSET_FRAMES
                || (measured.gain - 1.0).abs() > MAX_GAIN_ERROR
            {
                wrong.push(format!(
                    "{rate} Hz, pulse at {centre} s: offset {:+.4} frames, gain {:.5}",
                    measured.offset_frames, measured.gain
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "pulse misplaced or mis-scaled:\n{}",
        wrong.join("\n")
    );
}
