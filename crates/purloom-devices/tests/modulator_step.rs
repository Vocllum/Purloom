mod common;

use purloom_devices::modulator::{
    ModulatorError, Polarity, Rate, StepSource, Tick, CONTROL_FRAMES, MAX_STEPS,
};

const SAMPLE_RATE: f32 = 64.0;
const SEQUENCE: [f32; 4] = [0.0, 1.0, 0.5, 0.25];
const EIGHTHS: [f32; 7] = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75];
const TURN: f64 = 4_294_967_296.0;

fn sequencer(heights: &[f32]) -> StepSource {
    let mut source = StepSource::new(SAMPLE_RATE, heights.len()).unwrap();
    for (index, height) in heights.iter().enumerate() {
        source.set_step(index, *height);
    }
    source
}

fn after(source: &mut StepSource, frames: u32) -> f32 {
    source.advance(Tick::free(frames))
}

fn synced(heights: &[f32], period: f32) -> StepSource {
    let mut source = sequencer(heights);
    source.set_rate(Rate::Beats(period));
    source
}

fn at(source: &mut StepSource, beats: f64) -> f32 {
    source.advance(Tick::new(CONTROL_FRAMES, beats))
}

fn free_position(hz: f32, sample_rate: f32, frames: u64) -> (u64, f64) {
    let increment = (f64::from(hz) / f64::from(sample_rate) * TURN).round() as u128;
    let turns = (increment * u128::from(frames)) & u128::from(u64::MAX);
    ((turns >> 32) as u64, (turns & 0xFFFF_FFFF) as f64 / TURN)
}

#[test]
fn construction_rejects_invalid_step_counts() {
    for length in [0, MAX_STEPS + 1, usize::MAX] {
        assert_eq!(
            StepSource::new(SAMPLE_RATE, length).unwrap_err(),
            ModulatorError::InvalidStepCount
        );
    }
    assert_eq!(StepSource::new(SAMPLE_RATE, 1).unwrap().length(), 1);
    assert_eq!(
        StepSource::new(SAMPLE_RATE, MAX_STEPS).unwrap().length(),
        MAX_STEPS
    );
}

#[test]
fn unusable_sample_rates_count_as_48_khz_and_do_not_hide_a_bad_step_count() {
    for rate in [
        0.0,
        -0.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut source = StepSource::new(rate, 4).unwrap();
        let mut wanted = StepSource::new(48_000.0, 4).unwrap();
        for (index, height) in SEQUENCE.iter().enumerate() {
            source.set_step(index, *height);
            wanted.set_step(index, *height);
        }
        assert_eq!(source, wanted, "{rate}");
        assert_eq!(after(&mut source, 48_000), 0.0, "{rate}");
        assert_eq!(after(&mut source, 1), 1.0, "{rate}");
        assert_eq!(after(&mut wanted, 48_001), 1.0, "{rate}");
        assert_eq!(source, wanted, "{rate}");
        for length in [0, MAX_STEPS + 1] {
            assert_eq!(
                StepSource::new(rate, length).unwrap_err(),
                ModulatorError::InvalidStepCount,
                "{rate} {length}"
            );
        }
    }
}

#[test]
fn usable_sample_rates_set_the_cycle_length() {
    let mut source = StepSource::new(96_000.0, 4).unwrap();
    for (index, height) in SEQUENCE.iter().enumerate() {
        source.set_step(index, *height);
    }
    assert_eq!(after(&mut source, 48_001), 0.0);
    assert_eq!(after(&mut source, 48_000), 1.0);
}

#[test]
fn defaults_describe_a_silent_unipolar_sequencer_that_retriggers() {
    let source = StepSource::new(48_000.0, 8).unwrap();
    assert_eq!(source.output(), 0.0);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(source.rate(), Rate::Hz(1.0));
    assert_eq!(source.glide(), 0.0);
    assert!(source.retrigger());
    assert_eq!(source.length(), 8);
    for index in 0..MAX_STEPS {
        assert_eq!(source.step(index), 0.0);
    }
}

#[test]
fn hard_steps_hold_their_height_for_one_cycle_each() {
    let mut source = sequencer(&SEQUENCE);
    let mut frames = 0u32;
    for (total, expected) in [
        (0, 0.0),
        (32, 0.0),
        (63, 0.0),
        (64, 1.0),
        (96, 1.0),
        (127, 1.0),
        (128, 0.5),
        (191, 0.5),
        (192, 0.25),
        (255, 0.25),
        (256, 0.0),
        (320, 1.0),
        (448, 0.25),
        (512, 0.0),
    ] {
        let value = after(&mut source, total - frames);
        frames = total;
        assert_eq!(value, expected, "after {total} frames");
        assert_eq!(source.output(), expected, "after {total} frames");
    }
}

#[test]
fn the_rate_sets_how_many_steps_run_per_second() {
    let mut fast = sequencer(&SEQUENCE);
    fast.set_rate(Rate::Hz(2.0));
    assert_eq!(after(&mut fast, 31), 0.0);
    assert_eq!(after(&mut fast, 1), 1.0);
    assert_eq!(after(&mut fast, 32), 0.5);
    assert_eq!(after(&mut fast, 32), 0.25);
    assert_eq!(after(&mut fast, 32), 0.0);

    let mut slow = sequencer(&SEQUENCE);
    slow.set_rate(Rate::Hz(0.5));
    assert_eq!(after(&mut slow, 127), 0.0);
    assert_eq!(after(&mut slow, 1), 1.0);
    assert_eq!(after(&mut slow, 128), 0.5);
    assert_eq!(slow.rate(), Rate::Hz(0.5));
}

#[test]
fn glide_ramps_from_the_previous_step_over_the_glide_fraction() {
    let mut source = sequencer(&SEQUENCE);
    source.set_glide(0.5);
    let mut frames = 0u32;
    for (total, expected) in [
        (0, 0.25),
        (8, 0.1875),
        (16, 0.125),
        (24, 0.0625),
        (32, 0.0),
        (48, 0.0),
        (64, 0.0),
        (72, 0.25),
        (80, 0.5),
        (88, 0.75),
        (96, 1.0),
        (120, 1.0),
        (128, 1.0),
        (136, 0.875),
        (144, 0.75),
        (160, 0.5),
        (192, 0.5),
        (200, 0.4375),
        (208, 0.375),
        (224, 0.25),
        (255, 0.25),
        (256, 0.25),
        (264, 0.1875),
        (288, 0.0),
    ] {
        let value = after(&mut source, total - frames);
        frames = total;
        assert_eq!(value, expected, "after {total} frames");
    }
}

#[test]
fn full_glide_ramps_across_the_whole_step() {
    let mut source = sequencer(&SEQUENCE);
    source.set_glide(1.0);
    let mut frames = 0u32;
    for (total, expected) in [
        (64, 0.0),
        (80, 0.25),
        (96, 0.5),
        (112, 0.75),
        (128, 1.0),
        (144, 0.875),
        (160, 0.75),
        (176, 0.625),
        (192, 0.5),
    ] {
        let value = after(&mut source, total - frames);
        frames = total;
        assert_eq!(value, expected, "after {total} frames");
    }
}

#[test]
fn a_single_step_never_glides_away_from_itself() {
    let mut source = sequencer(&[0.75]);
    source.set_glide(0.5);
    for frames in [0, 5, 64, 1_000] {
        assert_eq!(after(&mut source, frames), 0.75);
    }
}

#[test]
fn glide_clamps_and_ignores_nan() {
    let mut source = sequencer(&SEQUENCE);
    for (value, expected) in [
        (0.3, 0.3),
        (f32::NAN, 0.3),
        (2.0, 1.0),
        (-1.0, 0.0),
        (f32::INFINITY, 1.0),
        (f32::NEG_INFINITY, 0.0),
        (0.0, 0.0),
    ] {
        source.set_glide(value);
        assert_eq!(source.glide(), expected, "{value}");
    }
}

#[test]
fn a_denormal_glide_behaves_like_a_hard_step_without_overflowing() {
    let mut source = sequencer(&SEQUENCE);
    source.set_glide(f32::from_bits(1));
    assert_eq!(after(&mut source, 64), 0.0);
    assert_eq!(after(&mut source, 1), 1.0);
    assert_eq!(after(&mut source, 63), 1.0);
    assert_eq!(after(&mut source, 1), 0.5);
}

#[test]
fn bipolar_maps_the_unit_height_onto_minus_one_to_one() {
    let mut source = sequencer(&SEQUENCE);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.output(), -1.0);
    assert_eq!(after(&mut source, 64), 1.0);
    assert_eq!(after(&mut source, 64), 0.0);
    assert_eq!(after(&mut source, 64), -0.5);
    assert_eq!(after(&mut source, 64), -1.0);

    let mut gliding = sequencer(&SEQUENCE);
    gliding.set_polarity(Polarity::Bipolar);
    gliding.set_glide(0.5);
    assert_eq!(after(&mut gliding, 72), -0.5);
    assert_eq!(after(&mut gliding, 8), 0.0);
}

#[test]
fn changing_the_polarity_keeps_the_output_inside_the_new_range() {
    let mut source = sequencer(&SEQUENCE);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), -1.0);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.output(), 0.0);
    after(&mut source, 64);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), 1.0);
    after(&mut source, 64);
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(source.output(), 0.0);
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.output(), 0.5);
}

#[test]
fn synced_steps_follow_the_musical_position() {
    let mut source = synced(&SEQUENCE, 1.0);
    for (beats, expected) in [
        (0.0, 0.0),
        (0.5, 0.0),
        (0.999, 0.0),
        (1.0, 1.0),
        (1.75, 1.0),
        (2.5, 0.5),
        (3.75, 0.25),
        (4.0, 0.0),
        (5.5, 1.0),
        (1000.0, 0.0),
        (1001.0, 1.0),
        (2.0, 0.5),
    ] {
        assert_eq!(at(&mut source, beats), expected, "at {beats} beats");
    }

    let mut halves = synced(&SEQUENCE, 0.5);
    for (beats, expected) in [
        (0.25, 0.0),
        (0.5, 1.0),
        (1.0, 0.5),
        (1.75, 0.25),
        (2.0, 0.0),
    ] {
        assert_eq!(at(&mut halves, beats), expected, "at {beats} beats");
    }

    let mut bars = synced(&SEQUENCE, 4.0);
    for (beats, expected) in [
        (3.0, 0.0),
        (4.0, 1.0),
        (11.0, 0.5),
        (12.0, 0.25),
        (16.0, 0.0),
    ] {
        assert_eq!(at(&mut bars, beats), expected, "at {beats} beats");
    }
}

#[test]
fn synced_steps_wrap_at_the_length() {
    let mut source = synced(&[0.5, 0.25, 0.75], 1.0);
    for (beats, expected) in [
        (2.0, 0.75),
        (3.0, 0.5),
        (4.0, 0.25),
        (5.0, 0.75),
        (6.0, 0.5),
        (300.0, 0.5),
        (301.0, 0.25),
    ] {
        assert_eq!(at(&mut source, beats), expected, "at {beats} beats");
    }
}

#[test]
fn synced_negative_positions_wrap_backwards_from_the_last_step() {
    let mut source = synced(&SEQUENCE, 1.0);
    for (beats, expected) in [
        (-0.5, 0.25),
        (-1.0, 0.25),
        (-1.5, 0.5),
        (-2.0, 0.5),
        (-2.5, 1.0),
        (-3.5, 0.0),
        (-4.0, 0.0),
        (-4.5, 0.25),
        (-8.0, 0.0),
    ] {
        assert_eq!(at(&mut source, beats), expected, "at {beats} beats");
    }
}

#[test]
fn synced_glide_interpolates_by_the_fraction_of_the_beat_period() {
    let mut source = synced(&SEQUENCE, 1.0);
    source.set_glide(0.5);
    for (beats, expected) in [
        (0.0, 0.25),
        (0.125, 0.1875),
        (0.5, 0.0),
        (1.0, 0.0),
        (1.25, 0.5),
        (1.5, 1.0),
        (2.25, 0.75),
        (3.125, 0.4375),
        (4.25, 0.125),
        (-0.75, 0.375),
        (-0.25, 0.25),
    ] {
        assert_eq!(at(&mut source, beats), expected, "at {beats} beats");
    }
}

#[test]
fn gate_on_restarts_a_free_running_sequence_at_the_first_step() {
    let mut source = sequencer(&SEQUENCE);
    assert_eq!(after(&mut source, 100), 1.0);
    source.gate_on(7.0);
    assert_eq!(source.output(), 0.0);
    assert_eq!(after(&mut source, 63), 0.0);
    assert_eq!(after(&mut source, 1), 1.0);
    assert_eq!(after(&mut source, 64), 0.5);

    let mut gliding = sequencer(&SEQUENCE);
    gliding.set_glide(0.5);
    after(&mut gliding, 200);
    gliding.gate_on(0.0);
    assert_eq!(gliding.output(), 0.25);
    assert_eq!(after(&mut gliding, 8), 0.1875);
    assert_eq!(after(&mut gliding, 24), 0.0);
}

#[test]
fn gate_on_restarts_a_synced_sequence_at_the_given_beat() {
    let mut source = synced(&SEQUENCE, 1.0);
    assert_eq!(at(&mut source, 2.5), 0.5);
    source.gate_on(2.5);
    assert_eq!(source.output(), 0.0);
    assert_eq!(at(&mut source, 3.0), 0.0);
    assert_eq!(at(&mut source, 3.5), 1.0);
    assert_eq!(at(&mut source, 4.5), 0.5);
    assert_eq!(at(&mut source, 5.5), 0.25);
    assert_eq!(at(&mut source, 6.5), 0.0);

    source.gate_on(0.25);
    assert_eq!(at(&mut source, 1.25), 1.0);
    assert_eq!(at(&mut source, 1.0), 0.0);
    assert_eq!(at(&mut source, 0.0), 0.25);
}

#[test]
fn gate_on_does_nothing_while_retrigger_is_off() {
    let mut free = sequencer(&SEQUENCE);
    free.set_retrigger(false);
    assert!(!free.retrigger());
    assert_eq!(after(&mut free, 100), 1.0);
    free.gate_on(3.0);
    assert_eq!(free.output(), 1.0);
    assert_eq!(after(&mut free, 28), 0.5);

    let mut locked = synced(&SEQUENCE, 1.0);
    locked.set_retrigger(false);
    assert_eq!(at(&mut locked, 2.5), 0.5);
    locked.gate_on(2.5);
    assert_eq!(locked.output(), 0.5);
    assert_eq!(at(&mut locked, 3.0), 0.25);

    locked.set_retrigger(true);
    assert!(locked.retrigger());
    locked.gate_on(3.0);
    assert_eq!(locked.output(), 0.0);
}

#[test]
fn gate_on_with_non_finite_beats_still_restarts_cleanly() {
    let mut source = synced(&SEQUENCE, 1.0);
    at(&mut source, 2.5);
    for beats in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
        source.gate_on(beats);
        assert_eq!(source.output(), 0.0, "{beats}");
    }
}

#[test]
fn length_changes_take_effect_on_the_running_sequence() {
    let heights = [0.0, 1.0, 0.5, 0.25, 0.75, 0.125];
    let mut source = sequencer(&heights);
    assert_eq!(after(&mut source, 320), 0.125);
    source.set_length(4);
    assert_eq!(source.length(), 4);
    assert_eq!(source.output(), 1.0);
    source.set_length(3);
    assert_eq!(source.output(), 0.5);
    source.set_length(1);
    assert_eq!(source.output(), 0.0);
    source.set_length(6);
    assert_eq!(source.output(), 0.125);
    assert_eq!(after(&mut source, 64), 0.0);
    source.set_length(2);
    assert_eq!(after(&mut source, 64), 1.0);
    assert_eq!(after(&mut source, 64), 0.0);
}

#[test]
fn heights_beyond_the_length_stay_stored_and_return_when_it_grows() {
    let mut source = sequencer(&SEQUENCE);
    source.set_length(2);
    assert_eq!(source.step(2), 0.5);
    assert_eq!(source.step(3), 0.25);
    assert_eq!(after(&mut source, 128), 0.0);
    assert_eq!(after(&mut source, 64), 1.0);
    source.set_length(4);
    assert_eq!(source.step(3), 0.25);
    assert_eq!(source.output(), 0.25);
    assert_eq!(after(&mut source, 64), 0.0);
}

#[test]
fn set_length_clamps_to_the_valid_range() {
    let mut source = sequencer(&SEQUENCE);
    for (requested, expected) in [
        (0, 1),
        (1, 1),
        (17, 17),
        (MAX_STEPS, MAX_STEPS),
        (MAX_STEPS + 1, MAX_STEPS),
        (usize::MAX, MAX_STEPS),
        (3, 3),
    ] {
        source.set_length(requested);
        assert_eq!(source.length(), expected, "{requested}");
    }
}

#[test]
fn length_changes_apply_to_synced_negative_positions() {
    let mut source = synced(&[0.5, 0.25, 0.75, 0.125, 0.0], 1.0);
    assert_eq!(at(&mut source, -1.0), 0.0);
    source.set_length(4);
    assert_eq!(source.output(), 0.125);
    assert_eq!(at(&mut source, -5.0), 0.125);
    source.set_length(3);
    assert_eq!(at(&mut source, -1.0), 0.75);
}

#[test]
fn set_step_clamps_heights_and_ignores_nan_and_bad_indices() {
    let mut source = StepSource::new(SAMPLE_RATE, 4).unwrap();
    for (height, expected) in [
        (0.4, 0.4),
        (f32::NAN, 0.4),
        (3.0, 1.0),
        (-3.0, 0.0),
        (f32::INFINITY, 1.0),
        (f32::NEG_INFINITY, 0.0),
        (0.75, 0.75),
    ] {
        source.set_step(2, height);
        assert_eq!(source.step(2), expected, "{height}");
    }
    source.set_step(MAX_STEPS, 0.5);
    source.set_step(usize::MAX, 0.5);
    for index in 0..MAX_STEPS {
        let expected = if index == 2 { 0.75 } else { 0.0 };
        assert_eq!(source.step(index), expected, "{index}");
    }
    assert_eq!(source.step(MAX_STEPS), 0.0);
    assert_eq!(source.step(usize::MAX), 0.0);
}

#[test]
fn every_step_slot_up_to_the_maximum_is_addressable() {
    let mut source = StepSource::new(SAMPLE_RATE, MAX_STEPS).unwrap();
    for index in 0..MAX_STEPS {
        source.set_step(index, index as f32 / 64.0);
    }
    for index in 0..MAX_STEPS {
        assert_eq!(source.step(index), index as f32 / 64.0);
    }
    assert_eq!(after(&mut source, 63 * 64), 63.0 / 64.0);
    assert_eq!(after(&mut source, 64), 0.0);
}

#[test]
fn editing_the_current_step_updates_the_output_immediately() {
    let mut source = sequencer(&SEQUENCE);
    after(&mut source, 64);
    source.set_step(1, 0.5);
    assert_eq!(source.output(), 0.5);
    source.set_step(2, 0.0);
    assert_eq!(source.output(), 0.5);
    source.set_glide(0.5);
    assert_eq!(source.output(), 0.0);
}

#[test]
fn unusable_rates_stop_the_sequence_where_it_is() {
    for rate in [
        Rate::Hz(0.0),
        Rate::Hz(-2.0),
        Rate::Hz(f32::INFINITY),
        Rate::Beats(0.0),
        Rate::Beats(-1.0),
        Rate::Beats(f32::INFINITY),
    ] {
        let mut source = sequencer(&SEQUENCE);
        assert_eq!(after(&mut source, 100), 1.0);
        source.set_rate(rate);
        assert_eq!(source.advance(Tick::new(u32::MAX, 99.0)), 1.0, "{rate:?}");
        assert_eq!(source.output(), 1.0, "{rate:?}");
    }
}

#[test]
fn nan_rates_are_ignored() {
    for rate in [Rate::Hz(f32::NAN), Rate::Beats(f32::NAN)] {
        let mut source = sequencer(&SEQUENCE);
        let mut reference = source;
        source.set_rate(rate);
        for frames in [0, 1, 4_800, 1_000_003, u32::MAX] {
            let tick = Tick::free(frames);
            assert_eq!(source.advance(tick), reference.advance(tick), "{rate:?}");
        }
        assert_eq!(source, reference);
    }
}

#[test]
fn free_running_results_match_the_closed_form_for_any_block_size() {
    let total = 1_000_003u32;
    let hz = 7.3;
    let sample_rate = 48_000.0;
    let (cycle, fraction) = free_position(hz, sample_rate, u64::from(total));
    let current = EIGHTHS[(cycle % 7) as usize];
    let previous = EIGHTHS[((cycle + 6) % 7) as usize];
    let ramp = (fraction / 0.5).min(1.0) as f32;
    let expectations = [
        (0.0, current),
        (0.5, previous + (current - previous) * ramp),
    ];
    for (glide, expected) in expectations {
        let mut start = StepSource::new(sample_rate, 7).unwrap();
        start.set_rate(Rate::Hz(hz));
        start.set_glide(glide);
        for (index, height) in EIGHTHS.iter().enumerate() {
            start.set_step(index, *height);
        }
        let mut whole = start;
        assert_eq!(whole.advance(Tick::free(total)), expected, "glide {glide}");
        for block in [1u32, 7, CONTROL_FRAMES, 480, 4_096] {
            let mut chunks = start;
            let mut left = total;
            while left > 0 {
                let step = left.min(block);
                chunks.advance(Tick::free(step));
                left -= step;
            }
            assert_eq!(chunks, whole, "glide {glide}, blocks of {block}");
        }
    }
}

#[test]
fn synced_results_depend_only_on_the_final_musical_position() {
    let target = 123.4375;
    let mut direct = synced(&EIGHTHS, 0.5);
    assert_eq!(direct.advance(Tick::new(1, target)), EIGHTHS[1]);

    let mut stepped = synced(&EIGHTHS, 0.5);
    let mut beats = 0.0;
    while beats < target {
        beats = (beats + 0.0625f64).min(target);
        stepped.advance(Tick::new(480, beats));
    }
    assert_eq!(stepped, direct);

    let mut huge = synced(&EIGHTHS, 0.5);
    huge.advance(Tick::new(u32::MAX, 3.0));
    huge.advance(Tick::new(0, 77.0));
    huge.advance(Tick::new(u32::MAX, target));
    assert_eq!(huge, direct);
}

#[test]
fn advancing_by_the_maximum_frame_count_is_exact_and_bounded() {
    let mut source = sequencer(&SEQUENCE);
    assert_eq!(after(&mut source, u32::MAX), 0.25);
    assert_eq!(after(&mut source, 0), 0.25);

    let mut gliding = sequencer(&SEQUENCE);
    gliding.set_glide(0.5);
    assert_eq!(after(&mut gliding, u32::MAX), 0.25);

    let mut three = sequencer(&[0.5, 0.25, 0.75]);
    assert_eq!(after(&mut three, u32::MAX), 0.5);

    let mut wrapped = sequencer(&EIGHTHS);
    let increment = (1.0 / f64::from(SAMPLE_RATE) * TURN).round() as u128;
    for call in 1..=200u128 {
        wrapped.advance(Tick::free(u32::MAX));
        let turns = (increment * u128::from(u32::MAX) * call) & u128::from(u64::MAX);
        let expected = EIGHTHS[((turns >> 32) % 7) as usize];
        assert_eq!(wrapped.output(), expected, "call {call}");
    }
}

#[test]
fn extreme_musical_positions_keep_the_output_valid() {
    let mut source = synced(&SEQUENCE, 0.25);
    source.set_glide(0.5);
    for polarity in [Polarity::Unipolar, Polarity::Bipolar] {
        source.set_polarity(polarity);
        for beats in [
            1e300,
            -1e300,
            f64::MAX,
            f64::MIN,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1e15,
            -1e15,
        ] {
            let value = source.advance(Tick::new(u32::MAX, beats));
            assert!(value.is_finite(), "{beats}");
            assert!(value >= polarity.min() && value <= 1.0, "{beats}: {value}");
        }
    }
    let mut tiny = synced(&SEQUENCE, f32::MIN_POSITIVE);
    for beats in [1e300, -1e300, 1e10] {
        let value = tiny.advance(Tick::new(32, beats));
        assert!((0.0..=1.0).contains(&value), "{beats}: {value}");
    }
}

#[test]
fn reset_returns_to_the_first_step_and_keeps_every_setting() {
    let mut source = sequencer(&SEQUENCE);
    source.set_polarity(Polarity::Bipolar);
    source.set_rate(Rate::Hz(2.0));
    source.set_retrigger(false);
    source.set_length(3);
    assert_eq!(after(&mut source, 32), 1.0);
    source.reset();
    assert_eq!(source.output(), -1.0);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.rate(), Rate::Hz(2.0));
    assert!(!source.retrigger());
    assert_eq!(source.length(), 3);
    assert_eq!(source.step(3), 0.25);
    assert_eq!(after(&mut source, 31), -1.0);
    assert_eq!(after(&mut source, 1), 1.0);

    let mut fresh = StepSource::new(SAMPLE_RATE, 4).unwrap();
    fresh.set_step(1, 0.9);
    after(&mut fresh, 100);
    fresh.reset();
    assert_eq!(fresh.output(), 0.0);
    assert_eq!(after(&mut fresh, 64), 0.9);
}

#[test]
fn reset_restores_the_origin_of_a_synced_sequence() {
    let mut source = synced(&SEQUENCE, 1.0);
    source.gate_on(10.5);
    assert_eq!(at(&mut source, 12.5), 0.5);
    source.reset();
    assert_eq!(source.output(), 0.0);
    assert_eq!(at(&mut source, 2.5), 0.5);
}

#[test]
fn identical_inputs_give_identical_outputs() {
    let mut first = sequencer(&EIGHTHS);
    first.set_glide(0.3);
    first.set_rate(Rate::Hz(3.3));
    let mut second = first;
    for index in 0..2_000u32 {
        let tick = Tick::new(index % 97, f64::from(index) * 0.01);
        assert_eq!(
            first.advance(tick).to_bits(),
            second.advance(tick).to_bits()
        );
    }
    assert_eq!(first, second);
}

#[test]
fn output_stays_finite_and_in_range_under_extreme_inputs() {
    let extremes = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        0.0,
        1.0,
        -1.0,
        0.5,
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut source = sequencer(&SEQUENCE);
    for _ in 0..20_000 {
        let pick = |value: u64| extremes[(value % extremes.len() as u64) as usize];
        match next() % 8 {
            0 => source.set_step((next() % 70) as usize, pick(next())),
            1 => source.set_glide(pick(next())),
            2 => source.set_length((next() % 80) as usize),
            3 => source.set_rate(if next() % 2 == 0 {
                Rate::Hz(pick(next()))
            } else {
                Rate::Beats(pick(next()))
            }),
            4 => source.set_polarity(if next() % 2 == 0 {
                Polarity::Unipolar
            } else {
                Polarity::Bipolar
            }),
            5 => source.gate_on(f64::from(pick(next()))),
            6 => source.reset(),
            _ => {
                let value = source.advance(Tick::new(next() as u32, f64::from(pick(next()))));
                assert_eq!(value, source.output());
            }
        }
        let value = source.output();
        assert!(value.is_finite());
        assert!(value >= source.polarity().min() && value <= 1.0, "{value}");
        assert!((1..=MAX_STEPS).contains(&source.length()));
    }
}

#[test]
fn setters_and_advancing_never_touch_the_heap() {
    let mut free = sequencer(&SEQUENCE);
    let mut synced = synced(&SEQUENCE, 0.25);
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        free.set_glide(0.4);
        free.set_polarity(Polarity::Bipolar);
        free.set_length(MAX_STEPS + 1);
        free.set_length(4);
        free.set_step(2, f32::NAN);
        free.set_step(70, 0.5);
        free.set_rate(Rate::Hz(3.5));
        free.set_retrigger(true);
        synced.set_glide(f32::INFINITY);
        synced.set_rate(Rate::Beats(0.5));
        for frame in 0..96_000u32 {
            sum += free.advance(Tick::free(CONTROL_FRAMES.max(frame % 5)));
            sum += synced.advance(Tick::new(CONTROL_FRAMES, f64::from(frame) * 0.01 - 100.0));
            if frame % 1_000 == 0 {
                free.gate_on(f64::from(frame));
                synced.gate_on(f64::from(frame));
                free.set_step((frame % 64) as usize, 0.5);
                synced.set_length((frame % 70) as usize);
            }
            sum += free.step(frame as usize % 80);
        }
        sum += free.advance(Tick::free(u32::MAX));
        free.reset();
        synced.reset();
        sum += free.output() + synced.output();
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
