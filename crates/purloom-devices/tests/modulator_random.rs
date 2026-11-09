mod common;

use purloom_devices::modulator::{Polarity, RandomMode, RandomSource, Rate, Tick, CONTROL_FRAMES};
use purloom_dsp::{Lfo, LfoShape};

const SAMPLE_RATE: f32 = 48_000.0;
const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
const SEEDS: [u64; 6] = [0, 1, 42, 0xDEAD_BEEF_CAFE_F00D, u64::MAX - 1, u64::MAX];
const MODES: [RandomMode; 2] = [RandomMode::SampleHold, RandomMode::Smooth];
const POLARITIES: [Polarity; 2] = [Polarity::Bipolar, Polarity::Unipolar];
const SEED_ZERO_WORDS: [u64; 4] = [
    0xE220_A839_7B1D_CDAF,
    0x6E78_9E6A_A1B9_65F4,
    0x06C4_5D18_8009_454F,
    0xF88B_B8A8_724C_81EC,
];
const SEED_1234567_WORDS: [u64; 5] = [
    6_457_827_717_110_365_317,
    3_203_168_211_198_807_973,
    9_817_491_932_198_370_423,
    4_593_380_528_125_082_431,
    16_408_922_859_458_223_821,
];

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn reference_word(seed: u64, index: u64) -> u64 {
    let mut state = seed;
    if index < 1 << 16 {
        for _ in 0..=index {
            state = state.wrapping_add(GAMMA);
        }
    } else {
        let back = u64::MAX - index;
        assert!(back < 1 << 16);
        for _ in 0..back {
            state = state.wrapping_sub(GAMMA);
        }
    }
    mix(state)
}

fn bipolar_value(word: u64) -> f32 {
    (word >> 40) as f32 / 16_777_216.0 * 2.0 - 1.0
}

fn shaped(polarity: Polarity, value: f32) -> f32 {
    match polarity {
        Polarity::Bipolar => value,
        Polarity::Unipolar => (value + 1.0) * 0.5,
    }
}

fn expected(seed: u64, cycle: u64, smooth_step: f32, mode: RandomMode, polarity: Polarity) -> f32 {
    let next = bipolar_value(reference_word(seed, cycle.wrapping_add(1)));
    let value = match mode {
        RandomMode::SampleHold => next,
        RandomMode::Smooth => {
            let previous = bipolar_value(reference_word(seed, cycle));
            previous + (next - previous) * smooth_step
        }
    };
    shaped(polarity, value)
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn closed_word(seed: u64, index: u64) -> u64 {
    mix(seed.wrapping_add(index.wrapping_add(1).wrapping_mul(GAMMA)))
}

fn expected_by_closed_form(seed: u64, cycle: u64, smooth_step: f32, mode: RandomMode) -> f32 {
    let next = bipolar_value(closed_word(seed, cycle.wrapping_add(1)));
    match mode {
        RandomMode::SampleHold => next,
        RandomMode::Smooth => {
            let previous = bipolar_value(closed_word(seed, cycle));
            previous + (next - previous) * smooth_step
        }
    }
}

fn build(seed: u64, mode: RandomMode, polarity: Polarity, rate: Rate) -> RandomSource {
    let mut source = RandomSource::new(SAMPLE_RATE, seed);
    source.set_mode(mode);
    source.set_polarity(polarity);
    source.set_rate(rate);
    source
}

fn synced(seed: u64, mode: RandomMode, polarity: Polarity) -> RandomSource {
    build(seed, mode, polarity, Rate::Beats(1.0))
}

fn in_range(source: &RandomSource) -> bool {
    let output = source.output();
    output.is_finite() && output >= source.polarity().min() && output <= 1.0
}

#[test]
fn construction_defaults_and_initial_output_follow_the_sequence() {
    let source = RandomSource::new(SAMPLE_RATE, 0);
    assert_eq!(source.mode(), RandomMode::SampleHold);
    assert_eq!(source.rate(), Rate::Hz(1.0));
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert!(source.retrigger());
    assert_eq!(source.seed(), 0);
    assert_eq!(source.output(), -2_297_540.0 / 16_777_216.0);

    let mut smooth = RandomSource::new(SAMPLE_RATE, 0);
    smooth.set_mode(RandomMode::Smooth);
    assert_eq!(smooth.output(), 12_861_776.0 / 16_777_216.0);
    smooth.set_polarity(Polarity::Unipolar);
    assert_eq!(smooth.output(), (12_861_776.0 / 16_777_216.0 + 1.0) * 0.5);

    for seed in SEEDS {
        for mode in MODES {
            for polarity in POLARITIES {
                let source = build(seed, mode, polarity, Rate::Hz(1.0));
                assert_eq!(
                    source.output(),
                    expected(seed, 0, 0.0, mode, polarity),
                    "{seed} {mode:?} {polarity:?}"
                );
            }
        }
    }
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
        for mode in MODES {
            let mut source = RandomSource::new(rate, 7);
            source.set_mode(mode);
            let mut wanted = RandomSource::new(SAMPLE_RATE, 7);
            wanted.set_mode(mode);
            assert_eq!(source, wanted, "{rate} {mode:?}");
            source.set_rate(Rate::Hz(12_000.0));
            wanted.set_rate(Rate::Hz(12_000.0));
            for frames in [1u32, 3, 40, 777, 100_000] {
                assert_eq!(
                    source.advance(Tick::free(frames)),
                    wanted.advance(Tick::free(frames)),
                    "{rate} {mode:?}"
                );
            }
        }
    }
}

#[test]
fn usable_sample_rates_set_the_cycle_length() {
    for (rate, frames) in [(SAMPLE_RATE, 64u32), (96_000.0, 128)] {
        let mut source = RandomSource::new(rate, 3);
        source.set_rate(Rate::Hz(750.0));
        let first = expected(3, 0, 0.0, RandomMode::SampleHold, Polarity::Bipolar);
        let second = expected(3, 1, 0.0, RandomMode::SampleHold, Polarity::Bipolar);
        assert_ne!(first, second);
        assert_eq!(source.advance(Tick::free(frames - 1)), first, "{rate}");
        assert_eq!(source.advance(Tick::free(1)), second, "{rate}");
    }
}

#[test]
fn sequence_matches_published_splitmix64_vectors() {
    for (seed, words) in [
        (0u64, &SEED_ZERO_WORDS[..]),
        (1_234_567, &SEED_1234567_WORDS[..]),
    ] {
        for (index, word) in words.iter().enumerate() {
            assert_eq!(reference_word(seed, index as u64), *word);
        }
        let mut smooth = synced(seed, RandomMode::Smooth, Polarity::Bipolar);
        let mut hold = synced(seed, RandomMode::SampleHold, Polarity::Bipolar);
        for cycle in 0..words.len() - 1 {
            let beats = cycle as f64;
            assert_eq!(
                smooth.advance(Tick::new(1, beats)),
                bipolar_value(words[cycle])
            );
            assert_eq!(
                hold.advance(Tick::new(1, beats)),
                bipolar_value(words[cycle + 1])
            );
        }
    }
}

#[test]
fn sequence_matches_the_reference_generator_at_both_ends_of_the_index_range() {
    for seed in SEEDS {
        for mode in MODES {
            for polarity in POLARITIES {
                let mut source = synced(seed, mode, polarity);
                for cycle in (0..6).map(|c| c as u64).chain((0..6).map(|k| u64::MAX - k)) {
                    let beats = cycle as i64 as f64;
                    for (fraction, step) in
                        [(0.0, 0.0), (0.25, 0.15625), (0.5, 0.5), (0.75, 0.84375)]
                    {
                        let output = source.advance(Tick::new(1, beats + fraction));
                        assert_eq!(
                            output,
                            expected(seed, cycle, step, mode, polarity),
                            "{seed} {mode:?} {polarity:?} cycle {cycle} fraction {fraction}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn smoothstep_weights_are_applied_at_hand_computed_points() {
    let mut source = synced(42, RandomMode::Smooth, Polarity::Bipolar);
    let previous = bipolar_value(reference_word(42, 3));
    let next = bipolar_value(reference_word(42, 4));
    for (fraction, weight) in [(0.0, 0.0), (0.25, 0.15625), (0.5, 0.5), (0.75, 0.84375)] {
        let output = source.advance(Tick::new(1, 3.0 + fraction));
        assert_eq!(smoothstep(fraction as f32), weight as f32);
        assert!(
            (output - (previous + (next - previous) * weight as f32)).abs() < 1e-6,
            "{fraction}"
        );
    }
    source.advance(Tick::new(1, 3.5));
    assert!((source.output() - (previous + next) * 0.5).abs() < 1e-6);
}

#[test]
fn smooth_mode_is_continuous_across_cycle_boundaries() {
    for seed in SEEDS {
        let mut source = synced(seed, RandomMode::Smooth, Polarity::Bipolar);
        for cycle in 0..20 {
            let before = source.advance(Tick::new(1, f64::from(cycle) + 1.0 - 1e-9));
            let after = source.advance(Tick::new(1, f64::from(cycle) + 1.0));
            assert!((before - after).abs() < 1e-5, "{seed} cycle {cycle}");
        }
    }
}

#[test]
fn sample_hold_is_constant_within_a_cycle_and_changes_between_cycles() {
    let mut source = synced(9, RandomMode::SampleHold, Polarity::Bipolar);
    for cycle in 0..50u64 {
        let first = source.advance(Tick::new(1, cycle as f64));
        for fraction in [0.001, 0.25, 0.5, 0.999] {
            assert_eq!(source.advance(Tick::new(1, cycle as f64 + fraction)), first);
        }
        assert_eq!(first, bipolar_value(reference_word(9, cycle + 1)));
    }
    let values: Vec<f32> = (0..50)
        .map(|c| source.advance(Tick::new(1, f64::from(c))))
        .collect();
    assert!(values.windows(2).all(|pair| pair[0] != pair[1]));
}

#[test]
fn free_running_output_matches_the_dsp_lfo_at_binary_exact_rates() {
    let chunkings: [&[u32]; 3] = [
        &[0, 1, 31, 32, 33, 480, 4_800, 1_000_003, 0, 17],
        &[1; 400],
        &[CONTROL_FRAMES; 5_000],
    ];
    for seed in SEEDS {
        for hz in [750.0, 3_000.0, 12_000.0, 24_000.0, 100_000.0] {
            for (mode, shape) in [
                (RandomMode::SampleHold, LfoShape::SampleHold),
                (RandomMode::Smooth, LfoShape::SmoothRandom),
            ] {
                for chunks in chunkings {
                    let mut lfo = Lfo::new(seed);
                    lfo.set_rate(hz, SAMPLE_RATE);
                    let mut bipolar = build(seed, mode, Polarity::Bipolar, Rate::Hz(hz));
                    let mut unipolar = build(seed, mode, Polarity::Unipolar, Rate::Hz(hz));
                    assert_eq!(bipolar.output(), lfo.value(shape));
                    for &frames in chunks {
                        let reference = lfo.advance(frames, shape);
                        let tick = Tick::free(frames);
                        assert_eq!(bipolar.advance(tick), reference, "{seed} {hz} {mode:?}");
                        assert_eq!(
                            unipolar.advance(tick),
                            (reference + 1.0) * 0.5,
                            "{seed} {hz} {mode:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_closed_form_words_equal_the_stepwise_generator() {
    for seed in SEEDS {
        for offset in 0..300u64 {
            assert_eq!(closed_word(seed, offset), reference_word(seed, offset));
            let high = u64::MAX - offset;
            assert_eq!(closed_word(seed, high), reference_word(seed, high));
        }
    }
}

#[test]
fn a_huge_advance_lands_on_the_wrapped_integer_turn_position() {
    for seed in [0, u64::MAX] {
        for hz in [0.37_f32, 440.0, 24_000.0] {
            let increment = ((f64::from(hz) / f64::from(SAMPLE_RATE)).min(0.5) * 4_294_967_296.0)
                .round() as u64;
            for mode in MODES {
                let mut source = build(seed, mode, Polarity::Bipolar, Rate::Hz(hz));
                let mut turns = 0u64;
                for frames in [1u32, 7, u32::MAX, u32::MAX, 3] {
                    turns = turns.wrapping_add(u64::from(frames) * increment);
                    let fraction = (turns & 0xFFFF_FFFF) as f64 / 4_294_967_296.0;
                    let t = (fraction as f32).min(f32::from_bits(1.0f32.to_bits() - 1));
                    assert_eq!(
                        source.advance(Tick::free(frames)),
                        expected_by_closed_form(seed, turns >> 32, smoothstep(t), mode),
                        "{seed} {hz} {mode:?} {frames}"
                    );
                }
            }
        }
    }
}

#[test]
fn free_running_output_follows_integer_phase_at_exact_rates() {
    for seed in SEEDS {
        for mode in MODES {
            let mut source = build(seed, mode, Polarity::Bipolar, Rate::Hz(12_000.0));
            for frames in 0..=40u64 {
                if frames > 0 {
                    source.advance(Tick::free(1));
                }
                let step = [0.0, 0.15625, 0.5, 0.84375][(frames % 4) as usize];
                assert_eq!(
                    source.output(),
                    expected(seed, frames / 4, step, mode, Polarity::Bipolar),
                    "{seed} {mode:?} frame {frames}"
                );
            }
        }
    }
}

#[test]
fn rates_above_half_the_sample_rate_run_at_half_the_sample_rate() {
    for mode in MODES {
        let mut fast = build(3, mode, Polarity::Bipolar, Rate::Hz(1.0e9));
        let mut nyquist = build(3, mode, Polarity::Bipolar, Rate::Hz(SAMPLE_RATE / 2.0));
        for frames in [1, 2, 3, 64, 12_345] {
            assert_eq!(
                fast.advance(Tick::free(frames)),
                nyquist.advance(Tick::free(frames))
            );
        }
        let mut exact = build(3, mode, Polarity::Bipolar, Rate::Hz(SAMPLE_RATE / 2.0));
        exact.advance(Tick::free(11));
        assert_eq!(exact.output(), expected(3, 5, 0.5, mode, Polarity::Bipolar));
    }
}

#[test]
fn unusable_rates_stop_the_source() {
    for rate in [
        Rate::Hz(0.0),
        Rate::Hz(-5.0),
        Rate::Hz(f32::INFINITY),
        Rate::Hz(f32::NEG_INFINITY),
        Rate::Beats(0.0),
        Rate::Beats(-1.0),
        Rate::Beats(f32::INFINITY),
    ] {
        for mode in MODES {
            let mut source = build(5, mode, Polarity::Bipolar, Rate::Hz(3.0));
            source.advance(Tick::new(10_000, 2.0));
            let held = source.output();
            source.set_rate(rate);
            assert_eq!(source.advance(Tick::new(u32::MAX, 99.0)), held, "{rate:?}");
            assert_eq!(source.advance(Tick::new(0, -4.0)), held, "{rate:?}");
        }
    }
}

#[test]
fn free_running_results_are_identical_for_any_partition_of_the_frames() {
    let total = 1_000_003u32;
    for seed in [0, 77] {
        for mode in MODES {
            for hz in [0.37, 7.0, 440.0, 24_000.0] {
                let mut whole = build(seed, mode, Polarity::Unipolar, Rate::Hz(hz));
                whole.advance(Tick::free(total));
                for block in [1u32, 7, CONTROL_FRAMES, 480, 4_096] {
                    let mut chunks = build(seed, mode, Polarity::Unipolar, Rate::Hz(hz));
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
    }
}

#[test]
fn synced_output_depends_only_on_the_final_musical_position() {
    for mode in MODES {
        for polarity in POLARITIES {
            let rate = Rate::Beats(0.5);
            let mut direct = build(11, mode, polarity, rate);
            direct.advance(Tick::new(1, 7.25));
            assert_eq!(
                direct.output(),
                expected(11, 14, 0.5, mode, polarity),
                "{mode:?} {polarity:?}"
            );
            for frames in [0, 1, CONTROL_FRAMES, 480, u32::MAX] {
                let mut other = build(11, mode, polarity, rate);
                for beats in [0.0, 100.5, -3.0, 7.0, 1e9, 7.125] {
                    other.advance(Tick::new(frames, beats));
                }
                other.advance(Tick::new(frames, 7.25));
                assert_eq!(direct, other, "{frames}");
            }
        }
    }
}

#[test]
fn synced_output_is_defined_before_the_origin() {
    let mut source = synced(8, RandomMode::SampleHold, Polarity::Bipolar);
    source.advance(Tick::new(32, -0.25));
    assert_eq!(source.output(), bipolar_value(reference_word(8, 0)));
    source.advance(Tick::new(32, -1.5));
    assert_eq!(source.output(), bipolar_value(reference_word(8, u64::MAX)));
}

#[test]
fn polarity_mapping_covers_the_documented_range() {
    for mode in MODES {
        let mut bipolar = build(21, mode, Polarity::Bipolar, Rate::Hz(24_000.0));
        let mut unipolar = build(21, mode, Polarity::Unipolar, Rate::Hz(24_000.0));
        let mut sum = 0.0f64;
        let mut low = f32::MAX;
        let mut high = f32::MIN;
        for _ in 0..8_192 {
            let a = bipolar.advance(Tick::free(1));
            let b = unipolar.advance(Tick::free(1));
            assert!((-1.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b));
            assert_eq!(b, (a + 1.0) * 0.5);
            sum += f64::from(b);
            low = low.min(a);
            high = high.max(a);
        }
        assert!((sum / 8_192.0 - 0.5).abs() < 0.05, "{mode:?}");
        assert!(low < -0.9 && high > 0.9, "{mode:?}");
    }
}

#[test]
fn polarity_and_mode_changes_recompute_the_output_immediately() {
    let mut source = synced(13, RandomMode::Smooth, Polarity::Bipolar);
    source.advance(Tick::new(1, 3.75));
    assert_eq!(
        source.output(),
        expected(13, 3, 0.84375, RandomMode::Smooth, Polarity::Bipolar)
    );
    source.set_polarity(Polarity::Unipolar);
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert_eq!(
        source.output(),
        expected(13, 3, 0.84375, RandomMode::Smooth, Polarity::Unipolar)
    );
    source.set_mode(RandomMode::SampleHold);
    assert_eq!(source.mode(), RandomMode::SampleHold);
    assert_eq!(
        source.output(),
        expected(13, 3, 0.0, RandomMode::SampleHold, Polarity::Unipolar)
    );
    source.set_polarity(Polarity::Bipolar);
    assert_eq!(
        source.output(),
        expected(13, 3, 0.0, RandomMode::SampleHold, Polarity::Bipolar)
    );
    assert!(in_range(&source));
}

#[test]
fn set_seed_takes_effect_immediately_and_recomputes_the_output() {
    for mode in MODES {
        let mut source = synced(1, mode, Polarity::Bipolar);
        source.advance(Tick::new(1, 6.5));
        for seed in SEEDS {
            source.set_seed(seed);
            assert_eq!(source.seed(), seed);
            assert_eq!(
                source.output(),
                expected(seed, 6, 0.5, mode, Polarity::Bipolar),
                "{seed} {mode:?}"
            );
        }
    }
    let mut fresh = RandomSource::new(SAMPLE_RATE, 5);
    fresh.advance(Tick::free(100_000));
    fresh.set_seed(0);
    fresh.reset();
    assert_eq!(fresh.output(), -2_297_540.0 / 16_777_216.0);
}

#[test]
fn different_seeds_give_different_sequences() {
    let mut a = synced(1, RandomMode::SampleHold, Polarity::Bipolar);
    let mut b = synced(2, RandomMode::SampleHold, Polarity::Bipolar);
    let differing = (0..100)
        .filter(|&cycle| {
            let beats = f64::from(cycle);
            a.advance(Tick::new(1, beats)) != b.advance(Tick::new(1, beats))
        })
        .count();
    assert!(differing > 95);
}

#[test]
fn gate_on_replays_the_sequence_from_cycle_zero_when_retrigger_is_on() {
    for mode in MODES {
        let mut running = build(31, mode, Polarity::Bipolar, Rate::Hz(440.0));
        let mut reference = running;
        running.advance(Tick::free(123_457));
        running.gate_on(12.5);
        assert_eq!(running.output(), reference.output());
        for frames in [0, 1, 32, 480, 9_999] {
            assert_eq!(
                running.advance(Tick::free(frames)),
                reference.advance(Tick::free(frames))
            );
        }
    }
}

#[test]
fn gate_on_places_cycle_zero_at_the_gate_position_when_synced() {
    for mode in MODES {
        let mut source = build(31, mode, Polarity::Bipolar, Rate::Beats(2.0));
        source.advance(Tick::new(32, 9.0));
        source.gate_on(10.0);
        assert_eq!(
            source.output(),
            expected(31, 0, 0.0, mode, Polarity::Bipolar)
        );
        source.advance(Tick::new(32, 11.0));
        assert_eq!(
            source.output(),
            expected(31, 0, 0.5, mode, Polarity::Bipolar)
        );
        source.advance(Tick::new(32, 12.0));
        assert_eq!(
            source.output(),
            expected(31, 1, 0.0, mode, Polarity::Bipolar)
        );
        source.gate_on(-3.0);
        source.advance(Tick::new(32, -1.0));
        assert_eq!(
            source.output(),
            expected(31, 1, 0.0, mode, Polarity::Bipolar)
        );
    }
}

#[test]
fn gate_on_with_non_finite_positions_stays_defined() {
    for beats in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300] {
        for rate in [Rate::Hz(5.0), Rate::Beats(1.0)] {
            let mut source = build(4, RandomMode::Smooth, Polarity::Unipolar, rate);
            source.advance(Tick::new(5_000, 3.3));
            source.gate_on(beats);
            assert!(in_range(&source), "{beats} {rate:?}");
        }
    }
}

#[test]
fn gate_on_does_nothing_when_retrigger_is_off() {
    for rate in [Rate::Hz(50.0), Rate::Beats(1.0)] {
        let mut source = build(31, RandomMode::Smooth, Polarity::Bipolar, rate);
        source.set_retrigger(false);
        assert!(!source.retrigger());
        source.advance(Tick::new(12_345, 4.5));
        let before = source;
        source.gate_on(100.0);
        assert_eq!(source, before);
        source.set_retrigger(true);
        source.gate_on(100.0);
        assert_ne!(source, before);
    }
}

#[test]
fn reset_restores_the_initial_state_and_keeps_every_setting() {
    for mode in MODES {
        for polarity in POLARITIES {
            for rate in [Rate::Hz(37.0), Rate::Beats(0.75)] {
                let mut fresh = build(99, mode, polarity, rate);
                fresh.set_retrigger(false);
                let initial = fresh.output();
                let mut used = fresh;
                used.set_retrigger(true);
                used.advance(Tick::new(333_333, 21.7));
                used.gate_on(5.5);
                used.advance(Tick::new(u32::MAX, 1e6));
                used.set_retrigger(false);
                used.reset();
                assert_eq!(used.output(), initial);
                assert_eq!(used, fresh);
                assert_eq!(
                    (used.mode(), used.polarity(), used.rate(), used.seed()),
                    (mode, polarity, rate, 99)
                );
                assert!(!used.retrigger());
                for frames in [1, 32, 5_000] {
                    assert_eq!(
                        used.advance(Tick::new(frames, 2.25)),
                        fresh.advance(Tick::new(frames, 2.25))
                    );
                }
            }
        }
    }
}

#[test]
fn extreme_inputs_keep_the_output_finite_and_in_range() {
    let beats = [
        0.0,
        -0.0,
        1e-300,
        -1e-300,
        1e15,
        -1e15,
        1e300,
        -1e300,
        f64::MAX,
        f64::MIN,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    let rates = [
        Rate::Hz(0.37),
        Rate::Hz(24_000.0),
        Rate::Hz(f32::MAX),
        Rate::Hz(f32::MIN_POSITIVE),
        Rate::Beats(0.25),
        Rate::Beats(f32::MIN_POSITIVE),
        Rate::Beats(f32::MAX),
    ];
    for seed in SEEDS {
        for mode in MODES {
            for polarity in POLARITIES {
                for rate in rates {
                    let mut source = build(seed, mode, polarity, rate);
                    for frames in [0, 1, CONTROL_FRAMES, u32::MAX, u32::MAX, 0] {
                        for &position in &beats {
                            let output = source.advance(Tick::new(frames, position));
                            assert_eq!(output, source.output());
                            assert!(in_range(&source), "{seed} {rate:?} {frames} {position}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn advancing_zero_frames_keeps_a_free_running_output() {
    for mode in MODES {
        let mut source = build(6, mode, Polarity::Bipolar, Rate::Hz(777.0));
        source.advance(Tick::free(12_345));
        let held = source;
        assert_eq!(source.advance(Tick::free(0)), held.output());
        assert_eq!(source, held);
    }
}

#[test]
fn identical_inputs_give_bit_identical_results() {
    let run = || {
        let mut source = build(2024, RandomMode::Smooth, Polarity::Bipolar, Rate::Hz(9.0));
        let mut bits = Vec::new();
        for frames in 0..2_000u32 {
            bits.push(
                source
                    .advance(Tick::new(frames % 97, f64::from(frames) * 0.01))
                    .to_bits(),
            );
        }
        bits
    };
    assert_eq!(run(), run());
    let original = RandomSource::new(SAMPLE_RATE, 3);
    let mut copy = original;
    copy.advance(Tick::free(10_000_000));
    assert_eq!(original, RandomSource::new(SAMPLE_RATE, 3));
    assert_ne!(original, copy);
}

#[test]
fn setters_and_processing_never_touch_the_heap() {
    let mut source = RandomSource::new(SAMPLE_RATE, 1);
    let mut total = 0.0f32;
    let events = common::heap_events(|| {
        for index in 0..96_000u32 {
            let mode = MODES[(index % 2) as usize];
            source.set_mode(mode);
            source.set_polarity(POLARITIES[((index / 2) % 2) as usize]);
            source.set_retrigger(index % 3 != 0);
            source.set_seed(u64::from(index));
            source.set_rate(match index % 4 {
                0 => Rate::Hz(f32::from((index % 977) as u16) * 0.5),
                1 => Rate::Beats(0.125 + f32::from((index % 31) as u16)),
                2 => Rate::Hz(f32::NAN),
                _ => Rate::Beats(f32::INFINITY),
            });
            if index % 1_000 == 0 {
                source.gate_on(f64::from(index) * 0.25);
                source.reset();
            }
            total += source.advance(Tick::new(
                CONTROL_FRAMES.max(index % 5),
                f64::from(index) * 0.01,
            ));
        }
        source.advance(Tick::free(u32::MAX));
        source.advance(Tick::new(u32::MAX, f64::NAN));
        total += source.output() + source.polarity().min();
    });
    assert_eq!(events, 0);
    assert!(total.is_finite());
}
