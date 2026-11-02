use purloom_audio_io::{Peak, PyramidBuilder, WaveformPyramid, LEAF_FRAMES};

fn noise(samples: usize, mut state: u64) -> Vec<f32> {
    (0..samples)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 40) as f32 / (1u64 << 23) as f32) - 1.0
        })
        .collect()
}

fn build(samples: &[f32], channels: u16, chunk_frames: usize) -> WaveformPyramid {
    let mut builder = PyramidBuilder::new(channels);
    for chunk in samples.chunks(chunk_frames * usize::from(channels)) {
        builder.push(chunk);
    }
    builder.finish()
}

fn brute_force(samples: &[f32], channels: usize, frames_per_bucket: usize) -> Vec<Peak> {
    let frames = samples.len() / channels;
    let mut peaks = Vec::new();
    for start in (0..frames).step_by(frames_per_bucket) {
        for channel in 0..channels {
            let values = (start..(start + frames_per_bucket).min(frames))
                .map(|frame| samples[frame * channels + channel]);
            peaks.push(Peak {
                min: values.clone().fold(f32::INFINITY, f32::min),
                max: values.fold(f32::NEG_INFINITY, f32::max),
            });
        }
    }
    peaks
}

#[test]
fn every_level_matches_brute_force_min_max_of_the_pcm() {
    for (frames, channels) in [
        (1, 1),
        (255, 2),
        (256, 2),
        (257, 1),
        (10_000, 2),
        (70_001, 3),
    ] {
        let samples = noise(frames * channels, frames as u64);
        let pyramid = build(&samples, channels as u16, 1_000);
        assert_eq!(pyramid.channels(), channels as u16);
        assert_eq!(pyramid.frames(), frames as u64);
        assert!(pyramid.level_count() >= 1);
        for level in 0..pyramid.level_count() {
            let bucket = pyramid.bucket_frames(level);
            assert_eq!(bucket, LEAF_FRAMES << level);
            assert_eq!(
                pyramid.level(level),
                brute_force(&samples, channels, bucket).as_slice(),
                "{frames} frames x{channels}, level {level}"
            );
        }
        let top = pyramid.level(pyramid.level_count() - 1);
        assert_eq!(top.len(), channels, "top level is one bucket");
    }
}

#[test]
fn chunking_of_the_input_does_not_change_the_pyramid() {
    let samples = noise(2 * 9_999, 7);
    let reference = build(&samples, 2, 9_999);
    for chunk in [1, 3, 255, 256, 257, 4_096] {
        assert_eq!(build(&samples, 2, chunk), reference, "chunk {chunk}");
    }
}

#[test]
fn empty_audio_has_no_levels() {
    let pyramid = PyramidBuilder::new(2).finish();
    assert_eq!(pyramid.frames(), 0);
    assert_eq!(pyramid.level_count(), 0);
}
