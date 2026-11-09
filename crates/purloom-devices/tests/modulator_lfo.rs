mod common;

use std::f64::consts::TAU;
use std::fmt::Debug;

use purloom_devices::modulator::{LfoSource, LfoWave, Polarity, Rate, Tick, CONTROL_FRAMES};
use purloom_dsp::{Lfo, LfoShape};

const SAMPLE_RATE: f32 = 48_000.0;
const WAVES: [LfoWave; 5] = [
    LfoWave::Sine,
    LfoWave::Triangle,
    LfoWave::SawUp,
    LfoWave::SawDown,
    LfoWave::Square,
];
const POLARITIES: [Polarity; 2] = [Polarity::Bipolar, Polarity::Unipolar];

fn lfo(sample_rate: f32) -> LfoSource {
    LfoSource::new(sample_rate)
}

fn configured(
    sample_rate: f32,
    wave: LfoWave,
    rate: Rate,
    polarity: Polarity,
    offset: f32,
) -> LfoSource {
    let mut lfo = lfo(sample_rate);
    lfo.set_wave(wave);
    lfo.set_rate(rate);
    lfo.set_polarity(polarity);
    lfo.set_phase_offset(offset);
    lfo
}

fn shape(wave: LfoWave, t: f64) -> f64 {
    match wave {
        LfoWave::Sine => (TAU * t).sin(),
        LfoWave::Triangle => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
        LfoWave::SawUp => 2.0 * t - 1.0,
        LfoWave::SawDown => 1.0 - 2.0 * t,
        LfoWave::Square => {
            if t < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
    }
}

fn expected(wave: LfoWave, polarity: Polarity, fraction: f64, offset: f64) -> f64 {
    let value = shape(wave, (fraction + offset).rem_euclid(1.0));
    match polarity {
        Polarity::Bipolar => value,
        Polarity::Unipolar => (value + 1.0) * 0.5,
    }
}

fn near_step(wave: LfoWave, fraction: f64, offset: f64) -> bool {
    let t = (fraction + offset).rem_euclid(1.0);
    wave == LfoWave::Square && (t < 1e-6 || (t - 0.5).abs() < 1e-6 || t > 1.0 - 1e-6)
}

fn increment(hz: f32, sample_rate: f32) -> u128 {
    ((f64::from(hz) / f64::from(sample_rate)).min(0.5) * 4_294_967_296.0).round() as u128
}

fn free_fraction(hz: f32, sample_rate: f32, frames: u64) -> f64 {
    let turns = increment(hz, sample_rate) * u128::from(frames);
    (turns & 0xFFFF_FFFF) as f64 / 4_294_967_296.0
}

fn assert_close(actual: f32, wanted: f64, context: &str) {
    assert!(
        (f64::from(actual) - wanted).abs() < 2e-6,
        "{context}: {actual} vs {wanted}"
    );
}

fn assert_in_range(lfo: &LfoSource, context: &str) {
    let output = lfo.output();
    assert!(output.is_finite(), "{context}: {output}");
    assert!(
        output >= lfo.polarity().min() && output <= 1.0,
        "{context}: {output}"
    );
}

fn shape_of(wave: LfoWave) -> LfoShape {
    match wave {
        LfoWave::Sine => LfoShape::Sine,
        LfoWave::Triangle => LfoShape::Triangle,
        LfoWave::SawUp => LfoShape::SawUp,
        LfoWave::SawDown => LfoShape::SawDown,
        LfoWave::Square => LfoShape::Square,
    }
}

#[test]
fn the_source_is_a_plain_copyable_value() {
    fn plain<T: Clone + Copy + Debug + PartialEq>() {}
    plain::<LfoSource>();
    plain::<LfoWave>();
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    for rate in [
        0.0,
        -0.0,
        -48_000.0,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        let mut source = LfoSource::new(rate);
        let mut expected = lfo(SAMPLE_RATE);
        assert_eq!(source, expected, "{rate}");
        source.set_rate(Rate::Hz(12_000.0));
        expected.set_rate(Rate::Hz(12_000.0));
        for step in [1u32, 2, 3, CONTROL_FRAMES, 777] {
            assert_eq!(
                source.advance(Tick::free(step)),
                expected.advance(Tick::free(step)),
                "{rate}"
            );
        }
        assert_eq!(source, expected, "{rate}");
    }
}

#[test]
fn usable_sample_rates_set_the_free_running_speed() {
    for (rate, first) in [(SAMPLE_RATE, -0.5), (96_000.0, -0.75), (192_000.0, -0.875)] {
        let mut source = configured(
            rate,
            LfoWave::SawUp,
            Rate::Hz(12_000.0),
            Polarity::Bipolar,
            0.0,
        );
        assert_eq!(source.advance(Tick::free(1)), first, "{rate}");
    }
}

#[test]
fn defaults_are_a_one_hertz_bipolar_sine_that_retriggers() {
    let lfo = lfo(SAMPLE_RATE);
    assert_eq!(lfo.wave(), LfoWave::Sine);
    assert_eq!(lfo.rate(), Rate::Hz(1.0));
    assert_eq!(lfo.polarity(), Polarity::Bipolar);
    assert_eq!(lfo.phase_offset(), 0.0);
    assert!(lfo.retrigger());
    assert_eq!(lfo.output(), 0.0);
}

#[test]
fn the_initial_output_is_the_shape_value_at_phase_zero() {
    for (wave, bipolar) in [
        (LfoWave::Sine, 0.0),
        (LfoWave::Triangle, 0.0),
        (LfoWave::SawUp, -1.0),
        (LfoWave::SawDown, 1.0),
        (LfoWave::Square, 1.0),
    ] {
        for polarity in POLARITIES {
            let mut lfo = lfo(SAMPLE_RATE);
            lfo.set_wave(wave);
            lfo.set_polarity(polarity);
            let wanted = match polarity {
                Polarity::Bipolar => bipolar,
                Polarity::Unipolar => (bipolar + 1.0) * 0.5,
            };
            assert_eq!(lfo.output(), wanted, "{wave:?} {polarity:?}");
        }
    }
    let mut unipolar = lfo(SAMPLE_RATE);
    unipolar.set_polarity(Polarity::Unipolar);
    assert_eq!(unipolar.output(), 0.5);
}

#[test]
fn every_shape_follows_its_closed_form_on_an_eight_step_cycle() {
    for wave in WAVES {
        for polarity in POLARITIES {
            let mut lfo = configured(8.0, wave, Rate::Hz(1.0), polarity, 0.0);
            for step in 1..=24u32 {
                let fraction = f64::from(step % 8) / 8.0;
                let output = lfo.advance(Tick::free(1));
                assert_eq!(output, lfo.output());
                assert_close(
                    output,
                    expected(wave, polarity, fraction, 0.0),
                    &format!("{wave:?} {polarity:?} step {step}"),
                );
            }
        }
    }
}

#[test]
fn reference_values_at_the_quarter_points_are_exact() {
    let mut saw_up = configured(4.0, LfoWave::SawUp, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    let mut saw_down = configured(4.0, LfoWave::SawDown, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    let mut triangle = configured(
        4.0,
        LfoWave::Triangle,
        Rate::Hz(1.0),
        Polarity::Bipolar,
        0.0,
    );
    let mut square = configured(4.0, LfoWave::Square, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    let mut sine = configured(4.0, LfoWave::Sine, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    let points = [
        (-0.5, 0.5, 1.0, 1.0, 1.0),
        (0.0, 0.0, 0.0, -1.0, 0.0),
        (0.5, -0.5, -1.0, -1.0, -1.0),
        (-1.0, 1.0, 0.0, 1.0, 0.0),
    ];
    for (up, down, tri, sq, sin) in points {
        assert_eq!(saw_up.advance(Tick::free(1)), up);
        assert_eq!(saw_down.advance(Tick::free(1)), down);
        assert_eq!(triangle.advance(Tick::free(1)), tri);
        assert_eq!(square.advance(Tick::free(1)), sq);
        assert_close(sine.advance(Tick::free(1)), sin, "sine");
    }
}

#[test]
fn unipolar_output_maps_the_bipolar_shape_into_zero_to_one() {
    for wave in WAVES {
        let mut bipolar = configured(8.0, wave, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
        let mut unipolar = configured(8.0, wave, Rate::Hz(1.0), Polarity::Unipolar, 0.0);
        for step in 0..16 {
            let signed = bipolar.advance(Tick::free(1));
            let unsigned = unipolar.advance(Tick::free(1));
            assert!((0.0..=1.0).contains(&unsigned), "{wave:?} {step}");
            assert_close(unsigned, (f64::from(signed) + 1.0) * 0.5, "mapping");
        }
    }
}

#[test]
fn phase_offset_shifts_the_shape_phase_and_wraps_into_one_turn() {
    for (offset, stored) in [
        (0.25, 0.25),
        (0.75, 0.75),
        (1.25, 0.25),
        (-0.25, 0.75),
        (2.0, 0.0),
        (-3.5, 0.5),
        (0.0, 0.0),
    ] {
        let mut lfo = lfo(8.0);
        lfo.set_phase_offset(offset);
        assert_eq!(lfo.phase_offset(), stored, "{offset}");
        for step in 1..=10u32 {
            let output = lfo.advance(Tick::free(1));
            assert_close(
                output,
                expected(
                    LfoWave::Sine,
                    Polarity::Bipolar,
                    f64::from(step % 8) / 8.0,
                    f64::from(stored),
                ),
                &format!("offset {offset} step {step}"),
            );
        }
    }
    let mut lfo = lfo(SAMPLE_RATE);
    lfo.set_phase_offset(0.25);
    assert_close(lfo.output(), 1.0, "offset applied to the held output");
    assert_close(lfo.advance(Tick::free(0)), 1.0, "offset at phase zero");
}

#[test]
fn phase_offset_ignores_nan_and_infinities_and_stays_below_one() {
    let mut lfo = lfo(SAMPLE_RATE);
    lfo.set_phase_offset(0.4);
    let before = lfo;
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        lfo.set_phase_offset(value);
        assert_eq!(lfo, before, "{value}");
    }
    for value in [
        -1e-20,
        -1e-9,
        -f32::MIN_POSITIVE,
        1.0 - f32::EPSILON,
        f32::MAX,
        f32::MIN,
    ] {
        lfo.set_phase_offset(value);
        let stored = lfo.phase_offset();
        assert!((0.0..1.0).contains(&stored), "{value}: {stored}");
        lfo.advance(Tick::free(CONTROL_FRAMES));
        assert_in_range(&lfo, "extreme offset");
    }
}

#[test]
fn setters_keep_the_output_consistent_with_the_current_phase() {
    let mut lfo = configured(8.0, LfoWave::SawUp, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    lfo.advance(Tick::free(6));
    assert_eq!(lfo.output(), 0.5);
    lfo.set_polarity(Polarity::Unipolar);
    assert_eq!(lfo.output(), 0.75);
    lfo.set_wave(LfoWave::SawDown);
    assert_eq!(lfo.output(), 0.25);
    lfo.set_wave(LfoWave::Square);
    assert_eq!(lfo.output(), 0.0);
    lfo.set_polarity(Polarity::Bipolar);
    assert_eq!(lfo.output(), -1.0);
    for polarity in POLARITIES {
        lfo.set_polarity(polarity);
        assert_in_range(&lfo, "polarity switch");
    }
}

#[test]
fn rate_setter_ignores_nan_and_clamps_to_half_the_sample_rate() {
    let mut lfo = configured(8.0, LfoWave::Square, Rate::Hz(2.0), Polarity::Bipolar, 0.0);
    let before = lfo;
    lfo.set_rate(Rate::Hz(f32::NAN));
    lfo.set_rate(Rate::Beats(f32::NAN));
    assert_eq!(lfo, before);

    for hz in [1e9, f32::MAX, 4.0] {
        let mut lfo = configured(8.0, LfoWave::Square, Rate::Hz(hz), Polarity::Bipolar, 0.0);
        assert_eq!(lfo.advance(Tick::free(1)), -1.0, "{hz}");
        assert_eq!(lfo.advance(Tick::free(1)), 1.0, "{hz}");
        assert_eq!(lfo.advance(Tick::free(1)), -1.0, "{hz}");
    }
}

#[test]
fn unusable_rates_hold_the_output() {
    for rate in [
        Rate::Hz(0.0),
        Rate::Hz(-3.0),
        Rate::Hz(f32::INFINITY),
        Rate::Hz(f32::NEG_INFINITY),
        Rate::Beats(0.0),
        Rate::Beats(-1.0),
        Rate::Beats(f32::INFINITY),
        Rate::Beats(f32::NEG_INFINITY),
    ] {
        let mut lfo = configured(8.0, LfoWave::SawUp, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
        lfo.advance(Tick::free(2));
        assert_eq!(lfo.output(), -0.5);
        lfo.set_rate(rate);
        assert_eq!(lfo.rate(), rate);
        assert_eq!(lfo.advance(Tick::new(u32::MAX, 123.5)), -0.5, "{rate:?}");
    }
}

#[test]
fn synced_rates_follow_the_musical_position_only() {
    for wave in WAVES {
        for polarity in POLARITIES {
            let mut lfo = configured(SAMPLE_RATE, wave, Rate::Beats(4.0), polarity, 0.125);
            for beats in [0.0, 0.5, 1.0, 1.3, 2.0, 3.99, 4.0, 17.75, 1000.5] {
                let output = lfo.advance(Tick::new(CONTROL_FRAMES, beats));
                let fraction = (beats / 4.0_f64).rem_euclid(1.0);
                if near_step(wave, fraction, 0.125) {
                    continue;
                }
                assert_close(
                    output,
                    expected(wave, polarity, fraction, 0.125),
                    &format!("{wave:?} {polarity:?} at {beats}"),
                );
            }
        }
    }
}

#[test]
fn synced_output_ignores_the_frame_count_and_the_earlier_ticks() {
    let wanted = expected(LfoWave::Sine, Polarity::Bipolar, 0.3, 0.0);
    let histories: [&[(u32, f64)]; 4] = [
        &[(CONTROL_FRAMES, 1.2)],
        &[(1, 0.1), (7, 0.4), (CONTROL_FRAMES, 1.2)],
        &[(u32::MAX, 9.0), (0, -3.0), (480, 1.2)],
        &[(CONTROL_FRAMES, f64::NAN), (u32::MAX, 1.2)],
    ];
    for history in histories {
        let mut lfo = configured(
            SAMPLE_RATE,
            LfoWave::Sine,
            Rate::Beats(4.0),
            Polarity::Bipolar,
            0.0,
        );
        let mut output = 0.0;
        for &(frames, beats) in history {
            output = lfo.advance(Tick::new(frames, beats));
        }
        assert_close(output, wanted, "synced history");
    }
}

#[test]
fn free_running_output_matches_the_closed_form_at_any_frame_count() {
    for wave in WAVES {
        for polarity in POLARITIES {
            for hz in [0.37_f32, 1.0, 5.0, 123.456, 12_000.0, 24_000.0] {
                let mut lfo = configured(SAMPLE_RATE, wave, Rate::Hz(hz), polarity, 0.2);
                let mut frames = 0u64;
                for step in [0u32, 1, 31, 32, 33, 4_800, 1_000_003, u32::MAX] {
                    let output = lfo.advance(Tick::free(step));
                    frames += u64::from(step);
                    let fraction = free_fraction(hz, SAMPLE_RATE, frames);
                    if near_step(wave, fraction, f64::from(lfo.phase_offset())) {
                        continue;
                    }
                    assert_close(
                        output,
                        expected(wave, polarity, fraction, f64::from(lfo.phase_offset())),
                        &format!("{wave:?} {polarity:?} {hz} Hz after {frames}"),
                    );
                }
            }
        }
    }
}

#[test]
fn waveforms_match_the_dsp_lfo_shapes_at_the_same_phase_within_a_millionth() {
    let mut phases: Vec<f32> = (0..64).map(|k| k as f32 / 64.0).collect();
    phases.extend([
        0.001,
        0.123_456_79,
        0.333_333_34,
        0.499_999_97,
        0.500_000_06,
        0.9,
        0.999_999_94,
    ]);
    for wave in WAVES {
        for &phase in &phases {
            let source = configured(SAMPLE_RATE, wave, Rate::Hz(1.0), Polarity::Bipolar, phase);
            let mut reference = Lfo::new(0);
            reference.retrigger(phase);
            let wanted = reference.value(shape_of(wave));
            assert!(
                (source.output() - wanted).abs() <= 1e-6,
                "{wave:?} at phase {phase}: {} vs {wanted}",
                source.output()
            );
        }
    }
}

#[test]
fn free_running_bipolar_output_matches_the_dsp_lfo_within_a_millionth_at_binary_exact_rates() {
    for wave in WAVES {
        for hz in [750.0_f32, 3_000.0, 12_000.0, 24_000.0, 100_000.0] {
            let mut source = configured(SAMPLE_RATE, wave, Rate::Hz(hz), Polarity::Bipolar, 0.0);
            let mut reference = Lfo::new(0);
            reference.set_rate(hz, SAMPLE_RATE);
            assert!((source.output() - reference.value(shape_of(wave))).abs() <= 1e-6);
            for step in [1u32, 32, 777, 48_000, 1_000_000, 0, 5] {
                let output = source.advance(Tick::free(step));
                let wanted = reference.advance(step, shape_of(wave));
                assert!(
                    (output - wanted).abs() <= 1e-6,
                    "{wave:?} {hz} Hz {step}: {output} vs {wanted}"
                );
            }
        }
    }
}

#[test]
fn results_do_not_depend_on_how_frames_are_split_into_blocks() {
    let total = 100_003u32;
    for wave in WAVES {
        for hz in [0.37_f32, 7.0, 440.0] {
            let mut whole = configured(SAMPLE_RATE, wave, Rate::Hz(hz), Polarity::Unipolar, 0.3);
            let wanted = whole.advance(Tick::free(total));
            for block in [1u32, 7, CONTROL_FRAMES, 480, 4_096] {
                let mut chunks =
                    configured(SAMPLE_RATE, wave, Rate::Hz(hz), Polarity::Unipolar, 0.3);
                let mut left = total;
                let mut output = chunks.output();
                while left > 0 {
                    let step = left.min(block);
                    output = chunks.advance(Tick::free(step));
                    left -= step;
                }
                assert_eq!(output, wanted, "{wave:?} {hz} Hz blocks of {block}");
                assert_eq!(chunks, whole, "{wave:?} {hz} Hz blocks of {block}");
            }
        }
    }
}

#[test]
fn gate_on_restarts_the_phase_when_retrigger_is_on() {
    let mut lfo = configured(8.0, LfoWave::SawUp, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    lfo.advance(Tick::free(3));
    assert_eq!(lfo.output(), -0.25);
    lfo.gate_on(10.0);
    assert_eq!(lfo.output(), -1.0);
    assert_eq!(lfo.advance(Tick::free(2)), -0.5);
    assert_eq!(lfo.advance(Tick::free(4)), 0.5);

    lfo.set_phase_offset(0.25);
    lfo.gate_on(11.0);
    assert_eq!(lfo.output(), -0.5);
    assert_eq!(lfo.advance(Tick::free(2)), 0.0);
}

#[test]
fn gate_on_restarts_a_synced_cycle_at_the_given_position() {
    let mut lfo = configured(
        SAMPLE_RATE,
        LfoWave::SawUp,
        Rate::Beats(2.0),
        Polarity::Bipolar,
        0.0,
    );
    lfo.advance(Tick::new(CONTROL_FRAMES, 5.0));
    lfo.gate_on(6.0);
    assert_eq!(lfo.output(), -1.0);
    assert_eq!(lfo.advance(Tick::new(CONTROL_FRAMES, 6.5)), -0.5);
    assert_eq!(lfo.advance(Tick::new(CONTROL_FRAMES, 7.0)), 0.0);
    assert_eq!(lfo.advance(Tick::new(CONTROL_FRAMES, 8.5)), -0.5);
}

#[test]
fn gate_on_does_nothing_when_retrigger_is_off() {
    let mut lfo = configured(8.0, LfoWave::SawUp, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    lfo.set_retrigger(false);
    assert!(!lfo.retrigger());
    lfo.advance(Tick::free(2));
    let before = lfo;
    lfo.gate_on(3.0);
    lfo.gate_on(f64::NAN);
    assert_eq!(lfo, before);
    assert_eq!(lfo.advance(Tick::free(2)), 0.0);
}

#[test]
fn gate_on_with_non_finite_beats_stays_in_range() {
    for beats in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300] {
        for rate in [Rate::Hz(3.0), Rate::Beats(0.5)] {
            let mut lfo = configured(
                SAMPLE_RATE,
                LfoWave::Triangle,
                rate,
                Polarity::Unipolar,
                0.5,
            );
            lfo.gate_on(beats);
            assert_in_range(&lfo, "gate");
            lfo.advance(Tick::new(CONTROL_FRAMES, beats));
            assert_in_range(&lfo, "advance");
        }
    }
}

#[test]
fn reset_restores_the_initial_state_and_keeps_every_setting() {
    for rate in [Rate::Hz(2.0), Rate::Beats(2.0)] {
        for wave in WAVES {
            let mut lfo = configured(8.0, wave, rate, Polarity::Unipolar, 0.375);
            lfo.set_retrigger(false);
            let fresh = {
                let mut fresh = configured(8.0, wave, rate, Polarity::Unipolar, 0.375);
                fresh.set_retrigger(false);
                fresh
            };
            let initial = lfo.output();
            lfo.advance(Tick::new(3, 7.3));
            lfo.set_retrigger(true);
            lfo.gate_on(2.0);
            lfo.set_retrigger(false);
            lfo.advance(Tick::new(5, 9.9));
            lfo.reset();
            assert_eq!(lfo.output(), initial, "{wave:?} {rate:?}");
            assert_eq!(lfo.wave(), wave);
            assert_eq!(lfo.rate(), rate);
            assert_eq!(lfo.polarity(), Polarity::Unipolar);
            assert_eq!(lfo.phase_offset(), 0.375);
            assert!(!lfo.retrigger());
            assert_eq!(lfo, fresh);
        }
    }
}

#[test]
fn reset_makes_the_next_cycle_start_from_phase_zero() {
    let mut lfo = configured(8.0, LfoWave::SawUp, Rate::Hz(1.0), Polarity::Bipolar, 0.0);
    lfo.advance(Tick::free(5));
    lfo.reset();
    assert_eq!(lfo.output(), -1.0);
    assert_eq!(lfo.advance(Tick::free(2)), -0.5);
}

#[test]
fn extreme_inputs_keep_the_output_finite_and_inside_the_polarity_range() {
    let rates = [
        Rate::Hz(f32::MIN_POSITIVE),
        Rate::Hz(1e-30),
        Rate::Hz(0.37),
        Rate::Hz(f32::MAX),
        Rate::Hz(f32::NAN),
        Rate::Beats(f32::MIN_POSITIVE),
        Rate::Beats(f32::MAX),
        Rate::Beats(0.25),
    ];
    let ticks = [
        Tick::new(u32::MAX, 0.0),
        Tick::new(0, 0.0),
        Tick::new(u32::MAX, f64::MAX),
        Tick::new(1, f64::MIN),
        Tick::new(32, f64::NAN),
        Tick::new(32, f64::INFINITY),
        Tick::new(32, f64::NEG_INFINITY),
        Tick::new(32, 1e300),
        Tick::new(32, -1e-20),
        Tick::new(u32::MAX, 123.456),
    ];
    for wave in WAVES {
        for polarity in POLARITIES {
            for rate in rates {
                let mut lfo = configured(SAMPLE_RATE, wave, rate, polarity, 0.9);
                for tick in ticks {
                    let output = lfo.advance(tick);
                    assert_eq!(output, lfo.output());
                    assert_in_range(&lfo, &format!("{wave:?} {rate:?} {tick:?}"));
                }
                lfo.gate_on(f64::MAX);
                assert_in_range(&lfo, "gate");
            }
        }
    }
}

#[test]
fn tiny_and_huge_sample_rates_are_usable() {
    for sample_rate in [f32::MIN_POSITIVE, 1.0, 1e9, f32::MAX] {
        let mut lfo = configured(
            sample_rate,
            LfoWave::Sine,
            Rate::Hz(1.0),
            Polarity::Bipolar,
            0.1,
        );
        lfo.advance(Tick::free(u32::MAX));
        assert_in_range(&lfo, "extreme sample rate");
    }
}

#[test]
fn identical_inputs_produce_identical_outputs() {
    let run = || {
        let mut lfo = configured(
            SAMPLE_RATE,
            LfoWave::Triangle,
            Rate::Hz(3.3),
            Polarity::Unipolar,
            0.6,
        );
        let mut outputs = Vec::new();
        for block in 0..400u32 {
            if block % 97 == 0 {
                lfo.gate_on(f64::from(block));
            }
            outputs.push(lfo.advance(Tick::free(1 + block % 70)).to_bits());
        }
        outputs
    };
    assert_eq!(run(), run());
}

#[test]
fn setters_and_long_advance_runs_never_touch_the_heap() {
    let mut lfo = lfo(SAMPLE_RATE);
    let mut sum = 0.0;
    let events = common::heap_events(|| {
        for block in 0..96_000u32 {
            if block % 1_000 == 0 {
                lfo.set_wave(WAVES[(block / 1_000) as usize % WAVES.len()]);
                lfo.set_rate(if block % 2_000 == 0 {
                    Rate::Hz(3.0 + block as f32 * 1e-3)
                } else {
                    Rate::Beats(0.25)
                });
                lfo.set_polarity(POLARITIES[(block / 1_000) as usize % 2]);
                lfo.set_phase_offset(block as f32 * 1e-4);
                lfo.set_phase_offset(f32::NAN);
                lfo.set_retrigger(block % 3_000 != 0);
                lfo.gate_on(f64::from(block));
            }
            sum += lfo.advance(Tick::new(
                CONTROL_FRAMES.max(block % 5),
                f64::from(block) * 0.01,
            ));
        }
        lfo.advance(Tick::free(u32::MAX));
        lfo.reset();
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
