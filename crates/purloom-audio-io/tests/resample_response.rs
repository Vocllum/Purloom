mod common;

use common::{sine, Encoding, WavBuilder};
use purloom_audio_io::{resample_to_rate, WavReader};

const SECONDS: usize = 2;

fn resample_mono(source_rate: u32, target_rate: u32, hz: f64) -> Vec<f32> {
    let frames = source_rate as usize * SECONDS;
    let samples = sine(frames, 1, source_rate, hz, 0.5);
    let bytes = WavBuilder::new(1, source_rate, Encoding::Float32).build(&samples);
    let mut reader = WavReader::new(bytes.as_slice()).unwrap();
    let mut out = Vec::new();
    resample_to_rate(&mut reader, target_rate, |chunk| {
        out.extend_from_slice(chunk);
        Ok(())
    })
    .unwrap();
    out
}

fn tone_amplitude(signal: &[f32], rate: u32, hz: f64) -> f64 {
    let margin = signal.len() / 4;
    let window = &signal[margin..signal.len() - margin];
    let (mut real, mut imaginary) = (0.0, 0.0);
    for (index, &value) in window.iter().enumerate() {
        let phase = 2.0 * std::f64::consts::PI * hz * (index + margin) as f64 / f64::from(rate);
        real += f64::from(value) * phase.cos();
        imaginary += f64::from(value) * phase.sin();
    }
    2.0 * real.hypot(imaginary) / window.len() as f64
}

fn gain_db(source_rate: u32, target_rate: u32, hz: f64) -> f64 {
    let out = resample_mono(source_rate, target_rate, hz);
    20.0 * (tone_amplitude(&out, target_rate, hz) / 0.5).log10()
}

const PAIRS: [(u32, u32); 9] = [
    (44_100, 48_000),
    (48_000, 44_100),
    (44_100, 96_000),
    (48_000, 96_000),
    (96_000, 48_000),
    (96_000, 44_100),
    (88_200, 44_100),
    (192_000, 48_000),
    (192_000, 44_100),
];

#[test]
fn the_passband_is_flat_to_twenty_kilohertz_for_common_rate_pairs() {
    for (source, target) in PAIRS {
        for hz in [1_000.0, 10_000.0, 17_000.0, 20_000.0] {
            let gain = gain_db(source, target, hz);
            assert!(
                gain.abs() <= 0.1,
                "{source} -> {target}, {hz} Hz: {gain:+.3} dB"
            );
        }
    }
}

#[test]
fn tones_above_the_lower_nyquist_frequency_are_removed() {
    for (source, target) in PAIRS {
        let nyquist = f64::from(source.min(target)) / 2.0;
        let hz = nyquist * 1.03;
        let gain = gain_db(source, target, hz);
        assert!(
            gain <= -100.0,
            "{source} -> {target}, {hz} Hz: {gain:+.1} dB"
        );
    }
}

#[test]
fn a_round_trip_through_a_second_rate_leaves_the_audible_band_unchanged() {
    for (first, second) in [(44_100, 48_000), (48_000, 96_000), (96_000, 44_100)] {
        let hz = 15_000.0;
        let samples = sine(first as usize * SECONDS, 1, first, hz, 0.5);
        let bytes = WavBuilder::new(1, first, Encoding::Float32).build(&samples);
        let mut reader = WavReader::new(bytes.as_slice()).unwrap();
        let mut forward = Vec::new();
        resample_to_rate(&mut reader, second, |chunk| {
            forward.extend_from_slice(chunk);
            Ok(())
        })
        .unwrap();
        let forward_samples: Vec<f64> = forward.iter().map(|&value| f64::from(value)).collect();
        let bytes = WavBuilder::new(1, second, Encoding::Float32).build(&forward_samples);
        let mut reader = WavReader::new(bytes.as_slice()).unwrap();
        let mut back = Vec::new();
        resample_to_rate(&mut reader, first, |chunk| {
            back.extend_from_slice(chunk);
            Ok(())
        })
        .unwrap();
        let amplitude = tone_amplitude(&back, first, hz);
        let gain = 20.0 * (amplitude / 0.5).log10();
        assert!(
            gain.abs() <= 0.05,
            "{first} -> {second} -> {first}: {gain:+.3} dB"
        );
    }
}
