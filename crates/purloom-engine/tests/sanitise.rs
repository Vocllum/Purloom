mod common;

use common::*;
use purloom_engine::{Engine, ProcessStats};

fn only_bus(
    pcm: &std::sync::Arc<purloom_audio_io::Pcm>,
    target: [f32; 2],
) -> purloom_engine::RenderPlan {
    plan(vec![bus(1, vec![whole(pcm, 0)], target)])
}

#[test]
fn non_finite_source_samples_become_silence_and_are_counted_per_sample() {
    let pcm = stereo(
        &[f32::NAN, 1.0, f32::INFINITY, 2.0, f32::NEG_INFINITY],
        &[3.0, f32::NEG_INFINITY, 4.0, f32::NAN, 5.0],
    );
    let (out, stats) = render_stats(only_bus(&pcm, [1.0, 1.0]), 5, 5);
    assert_same_bits("left", &[0.0, 1.0, 0.0, 2.0, 0.0], &left(&out));
    assert_same_bits("right", &[3.0, 0.0, 4.0, 0.0, 5.0], &right(&out));
    assert_eq!(stats.sanitized, 5);
}

#[test]
fn a_mono_source_with_a_non_finite_sample_loses_both_sides() {
    let pcm = mono(&[f32::NAN, 1.0, f32::INFINITY]);
    let (out, stats) = render_stats(only_bus(&pcm, [1.0, 1.0]), 3, 3);
    assert_same_bits("left", &[0.0, 1.0, 0.0], &left(&out));
    assert_same_bits("right", &[0.0, 1.0, 0.0], &right(&out));
    assert_eq!(stats.sanitized, 4);
}

#[test]
fn a_muted_bus_does_not_hide_a_non_finite_sample() {
    let pcm = mono(&[f32::NAN, f32::INFINITY, 1.0]);
    let (out, stats) = render_stats(only_bus(&pcm, [0.0, 0.0]), 3, 3);
    assert!(out.iter().all(|&sample| sample.to_bits() == 0));
    assert_eq!(stats.sanitized, 4);
}

#[test]
fn negative_zero_never_reaches_the_output() {
    let pcm = stereo(&[-0.0, -1.0, 0.0, -0.5], &[-0.0, -0.5, -0.0, 2.0]);
    let mixes = [[1.0, 1.0], [0.0, 0.0], [0.5, 0.0], [0.0, 0.25]];
    for target in mixes {
        let (out, stats) = render_stats(only_bus(&pcm, target), 4, 4);
        for (index, sample) in out.iter().enumerate() {
            if *sample == 0.0 {
                assert_eq!(sample.to_bits(), 0, "{target:?}: sample {index}");
            }
        }
        assert_eq!(stats.sanitized, 0);
    }
    let two = plan(vec![
        bus(1, vec![whole(&pcm, 0)], [0.0, 0.0]),
        bus(2, vec![whole(&pcm, 0)], [-0.0, -0.0]),
    ]);
    let (out, _) = render_stats(two, 4, 4);
    assert!(out.iter().all(|&sample| sample.to_bits() == 0));
}

#[test]
fn values_above_full_scale_pass_through_unlimited() {
    let pcm = mono(&[8.0, -8.0, 100.0]);
    let (out, stats) = render_stats(only_bus(&pcm, [4.0, 4.0]), 3, 3);
    assert_same_bits("left", &[32.0, -32.0, 400.0], &left(&out));
    assert_eq!(stats.sanitized, 0);
    let loud = mono(&[1.0e6]);
    let many = plan(
        (0..5)
            .map(|id| bus(id, vec![whole(&loud, 0)], [4.0, 4.0]))
            .collect(),
    );
    let (out, _) = render_stats(many, 1, 1);
    assert_eq!(out[0], 2.0e7);
}

#[test]
fn an_overflow_in_the_mix_is_sanitised_like_any_other_non_finite_value() {
    let pcm = mono(&[f32::MAX]);
    let (out, stats) = render_stats(only_bus(&pcm, [4.0, 4.0]), 1, 1);
    assert_eq!((out[0].to_bits(), out[1].to_bits()), (0, 0));
    assert_eq!(stats.sanitized, 2);
    let two = plan(vec![
        bus(1, vec![whole(&pcm, 0)], [1.0, 0.0]),
        bus(2, vec![whole(&pcm, 0)], [1.0, 1.0]),
    ]);
    let (out, stats) = render_stats(two, 1, 1);
    assert_eq!((out[0].to_bits(), out[1]), (0, f32::MAX));
    assert_eq!(stats.sanitized, 1);
}

#[test]
fn a_device_that_emits_non_finite_values_cannot_reach_the_output() {
    for poison in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for target in [[1.0, 1.0], [0.0, 0.0]] {
            let broken = plan(vec![bus_with(
                1,
                Vec::new(),
                vec![Box::new(Emit(poison))],
                target,
            )]);
            let (out, stats) = render_stats(broken, 10, 10);
            assert!(
                out.iter().all(|&sample| sample.to_bits() == 0),
                "{poison} {target:?}"
            );
            assert_eq!(stats.sanitized, 20, "{poison} {target:?}");
        }
    }
}

#[test]
fn one_bus_with_a_non_finite_sample_takes_that_side_of_the_frame_with_it() {
    let bad = mono(&[1.0, f32::NAN, 1.0]);
    let good = mono(&[10.0, 10.0, 10.0]);
    let two = plan(vec![
        bus(1, vec![whole(&bad, 0)], [1.0, 1.0]),
        bus(2, vec![whole(&good, 0)], [1.0, 1.0]),
    ]);
    let (out, stats) = render_stats(two, 3, 3);
    assert_same_bits("left", &[11.0, 0.0, 11.0], &left(&out));
    assert_eq!(stats.sanitized, 2);
}

#[test]
fn the_counter_starts_at_zero_and_adds_up_over_blocks() {
    let pcm = mono(&[f32::NAN, 1.0, f32::NAN, 1.0, f32::NAN, 1.0]);
    let (mut engine, mut processor) = Engine::new(config(), only_bus(&pcm, [1.0, 1.0])).unwrap();
    assert_eq!(processor.stats(), ProcessStats::default());
    engine.play().unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        let mut block = vec![0.0; 4];
        processor.process(&mut block);
        seen.push(processor.stats().sanitized);
    }
    assert_eq!(seen, vec![2, 4, 6]);
    let mut silent = vec![0.0; 8];
    processor.process(&mut silent);
    assert_eq!(processor.stats().sanitized, 6);
}

#[test]
fn legacy_note_plans_keep_a_clean_output() {
    let out = render(purloom_engine::RenderPlan::empty(), 100, 100);
    assert!(out.iter().all(|&sample| sample.to_bits() == 0));
}
