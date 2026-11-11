mod common;

use purloom_devices::modulator::{
    Clock, LfoSource, LfoWave, Polarity, RandomSource, Rate, StepSource, Tick, CONTROL_FRAMES,
    MAX_STEPS,
};
use purloom_dsp::{Lfo, LfoShape};

const SAMPLE_RATE: f32 = 48_000.0;

fn clock(rate: Rate) -> Clock {
    let mut clock = Clock::new(SAMPLE_RATE);
    clock.set_rate(rate);
    clock
}

fn expected_turns(hz: f32, frames: u64) -> u128 {
    let increment = (f64::from(hz) / f64::from(SAMPLE_RATE) * 4_294_967_296.0).round() as u128;
    increment * u128::from(frames)
}

fn assert_position(clock: &Clock, turns: u128) {
    let phase = clock.phase();
    assert_eq!(
        u128::from(phase.cycle),
        (turns >> 32) & u128::from(u64::MAX)
    );
    assert_eq!(
        phase.fraction,
        (turns & 0xFFFF_FFFF) as f64 / 4_294_967_296.0
    );
}

#[test]
fn constants_match_the_documented_control_period_and_step_limit() {
    assert_eq!(CONTROL_FRAMES, 32);
    assert_eq!(MAX_STEPS, 64);
}

#[test]
fn polarity_clamps_and_maps_reference_points() {
    assert_eq!(Polarity::Unipolar.min(), 0.0);
    assert_eq!(Polarity::Bipolar.min(), -1.0);
    for (value, unipolar, bipolar) in [
        (-3.0, 0.0, -1.0),
        (-0.25, 0.0, -0.25),
        (0.5, 0.5, 0.5),
        (7.0, 1.0, 1.0),
        (f32::NEG_INFINITY, 0.0, -1.0),
        (f32::INFINITY, 1.0, 1.0),
        (f32::NAN, 0.0, 0.0),
    ] {
        assert_eq!(Polarity::Unipolar.clamp(value), unipolar, "{value}");
        assert_eq!(Polarity::Bipolar.clamp(value), bipolar, "{value}");
    }
    for (unit, unipolar, bipolar) in [
        (0.0, 0.0, -1.0),
        (0.25, 0.25, -0.5),
        (1.0, 1.0, 1.0),
        (2.0, 1.0, 1.0),
        (-1.0, 0.0, -1.0),
        (f32::NAN, 0.0, -1.0),
    ] {
        assert_eq!(Polarity::Unipolar.from_unit(unit), unipolar, "{unit}");
        assert_eq!(Polarity::Bipolar.from_unit(unit), bipolar, "{unit}");
    }
    for (value, unipolar, bipolar) in [
        (-1.0, 0.0, -1.0),
        (0.0, 0.5, 0.0),
        (0.5, 0.75, 0.5),
        (1.0, 1.0, 1.0),
        (-9.0, 0.0, -1.0),
        (9.0, 1.0, 1.0),
        (f32::NAN, 0.5, 0.0),
    ] {
        assert_eq!(Polarity::Unipolar.from_bipolar(value), unipolar, "{value}");
        assert_eq!(Polarity::Bipolar.from_bipolar(value), bipolar, "{value}");
    }
}

#[test]
fn tick_constructors_carry_frames_and_beats() {
    assert_eq!(
        Tick::new(32, 1.5),
        Tick {
            frames: 32,
            beats: 1.5
        }
    );
    assert_eq!(
        Tick::free(7),
        Tick {
            frames: 7,
            beats: 0.0
        }
    );
}

#[test]
fn clocks_count_unusable_sample_rates_as_48_khz() {
    for rate in [
        0.0,
        -0.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::MIN,
    ] {
        let mut fallback = Clock::new(rate);
        let mut explicit = Clock::new(SAMPLE_RATE);
        assert_eq!(fallback.sample_rate(), SAMPLE_RATE, "{rate}");
        assert_eq!(fallback, explicit, "{rate}");
        fallback.set_rate(Rate::Hz(750.0));
        explicit.set_rate(Rate::Hz(750.0));
        fallback.advance(Tick::free(64));
        explicit.advance(Tick::free(64));
        assert_eq!(fallback, explicit, "{rate}");
        assert_eq!(fallback.phase().cycle, 1, "{rate}");
        assert_eq!(fallback.phase().fraction, 0.0, "{rate}");
    }
}

#[test]
fn clocks_keep_every_finite_positive_sample_rate() {
    for rate in [
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        1.0,
        44_100.0,
        SAMPLE_RATE,
        96_000.0,
        f32::MAX,
    ] {
        assert_eq!(Clock::new(rate).sample_rate(), rate);
    }
    let mut double = Clock::new(2.0 * SAMPLE_RATE);
    double.set_rate(Rate::Hz(750.0));
    double.advance(Tick::free(128));
    assert_eq!(double.phase().cycle, 1);
    assert_eq!(double.phase().fraction, 0.0);
}

#[test]
fn free_running_phase_follows_integer_turn_arithmetic() {
    for hz in [0.37, 1.0, 5.0, 123.456, 12_000.0, 24_000.0] {
        let mut clock = clock(Rate::Hz(hz));
        let mut frames = 0u64;
        for step in [0u32, 1, 31, 32, 33, 4_800, 1_000_003, u32::MAX] {
            clock.advance(Tick::free(step));
            frames += u64::from(step);
            assert_position(&clock, expected_turns(hz, frames));
        }
    }
}

#[test]
fn free_running_phase_is_identical_for_any_partition_of_the_frames() {
    let total = 3_000_017u32;
    for hz in [0.37, 7.0, 440.0, 24_000.0] {
        let mut whole = clock(Rate::Hz(hz));
        whole.advance(Tick::free(total));
        for block in [1u32, 7, CONTROL_FRAMES, 480, 4_096] {
            let mut chunks = clock(Rate::Hz(hz));
            let mut left = total;
            while left > 0 {
                let step = left.min(block);
                chunks.advance(Tick::free(step));
                left -= step;
            }
            assert_eq!(whole, chunks, "{hz} Hz in blocks of {block}");
        }
    }
}

#[test]
fn free_running_clock_matches_the_dsp_lfo_phase_at_binary_exact_rates() {
    for hz in [750.0, 3_000.0, 12_000.0, 24_000.0] {
        let mut clock = clock(Rate::Hz(hz));
        let mut lfo = Lfo::new(1);
        lfo.set_rate(hz, SAMPLE_RATE);
        for step in [1u32, 32, 777, 48_000, 1_000_000] {
            lfo.advance(step, LfoShape::Sine);
            clock.advance(Tick::free(step));
            assert_eq!(
                clock.phase().fraction_f32(),
                lfo.phase(),
                "{hz} Hz after {step}"
            );
        }
        assert!(clock.phase().cycle > 0, "{hz} Hz");
    }
}

#[test]
fn rates_above_half_the_sample_rate_run_at_half_the_sample_rate() {
    let mut fast = clock(Rate::Hz(100_000.0));
    let mut nyquist = clock(Rate::Hz(SAMPLE_RATE / 2.0));
    fast.advance(Tick::free(12_345));
    nyquist.advance(Tick::free(12_345));
    assert_eq!(fast.phase(), nyquist.phase());
    assert_position(&fast, (1u128 << 31) * 12_345);
}

#[test]
fn only_nan_rates_report_is_nan() {
    assert!(Rate::Hz(f32::NAN).is_nan());
    assert!(Rate::Beats(f32::NAN).is_nan());
    for rate in [
        Rate::Hz(1.0),
        Rate::Hz(0.0),
        Rate::Hz(f32::INFINITY),
        Rate::Beats(-1.0),
        Rate::Beats(f32::NEG_INFINITY),
    ] {
        assert!(!rate.is_nan(), "{rate:?}");
    }
}

#[test]
fn unusable_rates_stop_the_clock() {
    for rate in [
        Rate::Hz(0.0),
        Rate::Hz(-5.0),
        Rate::Hz(f32::NAN),
        Rate::Hz(f32::INFINITY),
        Rate::Beats(0.0),
        Rate::Beats(-1.0),
        Rate::Beats(f32::NAN),
        Rate::Beats(f32::INFINITY),
    ] {
        let mut clock = clock(Rate::Hz(3.0));
        clock.advance(Tick::new(10_000, 2.0));
        let held = clock.phase();
        clock.set_rate(rate);
        clock.advance(Tick::new(u32::MAX, 99.0));
        assert_eq!(clock.phase(), held, "{rate:?}");
    }
}

#[test]
fn synced_phase_is_a_function_of_the_musical_position() {
    let mut clock = clock(Rate::Beats(0.25));
    for (beats, cycle, fraction) in [
        (0.0, 0u64, 0.0),
        (0.125, 0, 0.5),
        (0.25, 1, 0.0),
        (1.3, 5, 0.2),
        (2.0, 8, 0.0),
        (1000.0625, 4_000, 0.25),
    ] {
        clock.advance(Tick::new(CONTROL_FRAMES, beats));
        let phase = clock.phase();
        assert_eq!(phase.cycle, cycle, "{beats}");
        assert!(
            (phase.fraction - fraction).abs() < 1e-9,
            "{beats}: {}",
            phase.fraction
        );
    }
    let mut other = self::clock(Rate::Beats(0.25));
    other.advance(Tick::new(1, 1.3));
    clock.advance(Tick::new(u32::MAX, 1.3));
    assert_eq!(other.phase(), clock.phase());
}

#[test]
fn synced_phase_handles_positions_before_zero_and_non_finite_beats() {
    let mut clock = clock(Rate::Beats(1.0));
    clock.advance(Tick::new(32, -0.25));
    assert_eq!(clock.phase().cycle, u64::MAX);
    assert!((clock.phase().fraction - 0.75).abs() < 1e-12);
    clock.advance(Tick::new(32, -1e-20));
    assert!(clock.phase().fraction < 1.0);
    for beats in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        clock.advance(Tick::new(32, beats));
        assert_eq!(
            (clock.phase().cycle, clock.phase().fraction),
            (0, 0.0),
            "{beats}"
        );
    }
    clock.advance(Tick::new(32, 1e300));
    assert!(clock.phase().fraction < 1.0 && clock.phase().fraction >= 0.0);
}

#[test]
fn restart_places_the_requested_start_phase_at_the_given_moment() {
    let mut synced = clock(Rate::Beats(2.0));
    synced.advance(Tick::new(32, 9.0));
    synced.restart(10.0, 0.25);
    assert_eq!(synced.phase().cycle, 0);
    assert!((synced.phase().fraction - 0.25).abs() < 1e-12);
    synced.advance(Tick::new(32, 11.0));
    assert_eq!(synced.phase().cycle, 0);
    assert!((synced.phase().fraction - 0.75).abs() < 1e-12);
    synced.advance(Tick::new(32, 11.5));
    assert_eq!(synced.phase().cycle, 1);
    assert!(synced.phase().fraction.abs() < 1e-12);
    synced.advance(Tick::new(32, 12.0));
    assert_eq!(synced.phase().cycle, 1);
    assert!((synced.phase().fraction - 0.25).abs() < 1e-12);
    synced.restart(10.0, 0.3);
    assert_eq!(synced.phase().cycle, 0);
    assert!((synced.phase().fraction - 0.3).abs() < 1e-12);

    let mut free = clock(Rate::Hz(2.0));
    free.advance(Tick::free(100_000));
    free.restart(5.0, 0.5);
    assert_eq!(free.phase().cycle, 0);
    assert_eq!(free.phase().fraction, 0.5);
    free.restart(5.0, -0.25);
    assert_eq!(free.phase().fraction, 0.75);
    free.restart(5.0, f64::NAN);
    assert_eq!(free.phase().fraction, 0.0);
    free.restart(5.0, 0.999_999_999_9);
    assert!(free.phase().fraction < 1.0);
    assert_eq!(free.phase().cycle, 0);
}

#[test]
fn reset_returns_to_the_initial_phase_and_keeps_the_rate() {
    let mut clock = clock(Rate::Beats(0.5));
    clock.restart(3.0, 0.5);
    clock.advance(Tick::new(32, 4.0));
    clock.reset();
    assert_eq!((clock.phase().cycle, clock.phase().fraction), (0, 0.0));
    assert_eq!(clock.rate(), Rate::Beats(0.5));
    clock.advance(Tick::new(32, 1.0));
    assert_eq!(clock.phase().cycle, 2);
}

#[test]
fn advancing_the_clock_never_touches_the_heap() {
    let mut free = clock(Rate::Hz(5.0));
    let mut synced = clock(Rate::Beats(0.25));
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for frame in 0..96_000u32 {
            free.advance(Tick::free(CONTROL_FRAMES.max(frame % 5)));
            synced.advance(Tick::new(CONTROL_FRAMES, f64::from(frame) * 0.01));
            if frame % 1_000 == 0 {
                free.restart(f64::from(frame), 0.5);
                synced.restart(f64::from(frame), 0.25);
            }
            sum += free.phase().fraction + synced.phase().fraction;
        }
        free.advance(Tick::free(u32::MAX));
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}

#[test]
fn synced_phase_stays_finite_when_position_over_period_overflows() {
    let mut clock = clock(Rate::Beats(f32::MIN_POSITIVE));
    for beats in [1e300, -1e300, 1e10] {
        clock.advance(Tick::new(32, beats));
        let fraction = clock.phase().fraction;
        assert!((0.0..1.0).contains(&fraction), "{beats}: {fraction}");
    }
}

#[test]
fn synced_positions_saturate_at_two_to_the_fifty_second_cycle() {
    let mut clock = clock(Rate::Beats(1.0));
    clock.advance(Tick::new(32, 4.0e15));
    assert_eq!(clock.phase().cycle, 4_000_000_000_000_000);
    assert_eq!(clock.phase().fraction, 0.0);
    clock.advance(Tick::new(32, 6.0e15));
    assert_eq!(clock.phase().cycle, 1u64 << 52);
    assert_eq!(clock.phase().fraction, 0.0);
    clock.advance(Tick::new(32, -6.0e15));
    assert_eq!(clock.phase().cycle, (-(1i64 << 52)) as u64);
    assert_eq!(clock.phase().fraction, 0.0);
}

#[test]
fn a_gate_in_free_running_mode_leaves_the_synced_grid_alone() {
    let mut clock = clock(Rate::Hz(1.0));
    clock.restart(10.3, 0.25);
    clock.set_rate(Rate::Beats(1.0));
    clock.advance(Tick::new(32, 10.3));
    assert_eq!(clock.phase().cycle, 10);
    assert!((clock.phase().fraction - 0.3).abs() < 1e-9);

    let mut stopped = self::clock(Rate::Beats(0.0));
    stopped.restart(7.7, 0.0);
    stopped.set_rate(Rate::Beats(1.0));
    stopped.advance(Tick::new(32, 7.7));
    assert_eq!(stopped.phase().cycle, 7);
    assert!((stopped.phase().fraction - 0.7).abs() < 1e-9);
}

#[test]
fn a_non_finite_gate_position_restarts_like_a_gate_at_zero() {
    let mut nan = clock(Rate::Beats(0.5));
    let mut zero = clock(Rate::Beats(0.5));
    nan.restart(f64::NAN, 0.25);
    zero.restart(0.0, 0.25);
    assert_eq!(nan.phase(), zero.phase());
    nan.advance(Tick::new(32, 1.3));
    zero.advance(Tick::new(32, 1.3));
    assert_eq!(nan.phase(), zero.phase());

    let mut lfo_nan = LfoSource::new(SAMPLE_RATE);
    let mut lfo_zero = lfo_nan;
    let mut random_nan = RandomSource::new(SAMPLE_RATE, 5);
    let mut random_zero = random_nan;
    let mut step_nan = StepSource::new(SAMPLE_RATE, 4).unwrap();
    for index in 0..4 {
        step_nan.set_step(index, 0.2 * (index + 1) as f32);
    }
    let mut step_zero = step_nan;
    lfo_nan.set_wave(LfoWave::SawUp);
    lfo_zero.set_wave(LfoWave::SawUp);
    for rate in [Rate::Beats(0.5), Rate::Beats(0.3)] {
        lfo_nan.set_rate(rate);
        lfo_zero.set_rate(rate);
        random_nan.set_rate(rate);
        random_zero.set_rate(rate);
        step_nan.set_rate(rate);
        step_zero.set_rate(rate);
        lfo_nan.gate_on(f64::NAN);
        lfo_zero.gate_on(0.0);
        random_nan.gate_on(f64::NAN);
        random_zero.gate_on(0.0);
        step_nan.gate_on(f64::NAN);
        step_zero.gate_on(0.0);
        for beats in [0.4, 1.3, 2.9] {
            let tick = Tick::new(CONTROL_FRAMES, beats);
            assert_eq!(
                lfo_nan.advance(tick),
                lfo_zero.advance(tick),
                "lfo {rate:?}"
            );
            assert_eq!(
                random_nan.advance(tick),
                random_zero.advance(tick),
                "random {rate:?}"
            );
            assert_eq!(
                step_nan.advance(tick),
                step_zero.advance(tick),
                "step {rate:?}"
            );
        }
    }
}
