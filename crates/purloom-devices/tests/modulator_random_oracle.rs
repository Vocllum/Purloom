mod common;

use purloom_devices::modulator::{Polarity, RandomMode, RandomSource, Rate, Tick};
use purloom_dsp::{Lfo, LfoShape};

const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
const TURN: f64 = 4_294_967_296.0;
const MASK: u64 = 0xFFFF_FFFF;
const BELOW_ONE: f32 = 0.999_999_94;

const SEEDS: [u64; 6] = [0, 1, 12_345, 0xDEAD_BEEF_CAFE_F00D, u64::MAX - 1, u64::MAX];

fn mix(z: u64) -> u64 {
    let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn word(seed: u64, index: u64) -> u64 {
    mix(seed.wrapping_add(index.wrapping_add(1).wrapping_mul(GAMMA)))
}

fn from_top24(top: u32) -> f32 {
    (top as f32 / 16_777_216.0) * 2.0 - 1.0
}

fn r(seed: u64, index: u64) -> f32 {
    from_top24((word(seed, index) >> 40) as u32)
}

fn shape(polarity: Polarity, bipolar: f32) -> f32 {
    match polarity {
        Polarity::Bipolar => bipolar,
        Polarity::Unipolar => (bipolar + 1.0) * 0.5,
    }
}

fn value(seed: u64, mode: RandomMode, polarity: Polarity, cycle: u64, fraction: f64) -> f32 {
    let f = (fraction as f32).min(BELOW_ONE);
    let bipolar = match mode {
        RandomMode::SampleHold => r(seed, cycle.wrapping_add(1)),
        RandomMode::Smooth => {
            let a = r(seed, cycle);
            let b = r(seed, cycle.wrapping_add(1));
            a + (b - a) * (f * f * (3.0 - 2.0 * f))
        }
    };
    shape(polarity, bipolar)
}

fn increment(hz: f32, sample_rate: f32) -> u64 {
    if hz.is_finite() && hz > 0.0 {
        ((f64::from(hz) / f64::from(sample_rate)).min(0.5) * TURN).round() as u64
    } else {
        0
    }
}

fn free_value(seed: u64, mode: RandomMode, polarity: Polarity, turns: u64) -> f32 {
    value(
        seed,
        mode,
        polarity,
        turns >> 32,
        (turns & MASK) as f64 / TURN,
    )
}

fn beat_position(beats: f64, origin: f64, period: f64) -> (u64, f64) {
    let position = (beats - origin) / period;
    let whole = position.floor();
    (whole as i64 as u64, position - whole)
}

fn make(
    sample_rate: f32,
    seed: u64,
    mode: RandomMode,
    polarity: Polarity,
    rate: Rate,
) -> RandomSource {
    let mut source = RandomSource::new(sample_rate, seed);
    source.set_mode(mode);
    source.set_polarity(polarity);
    source.set_rate(rate);
    source
}

fn in_range(source: &RandomSource) -> bool {
    let out = source.output();
    out.is_finite() && out >= source.polarity().min() && out <= 1.0
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(GAMMA);
        mix(self.0)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

#[test]
fn reference_generator_reproduces_the_published_splitmix64_vectors() {
    let raw = |seed: u64| (0..4).map(|i| word(seed, i)).collect::<Vec<_>>();
    assert_eq!(
        raw(0),
        [
            0xE220_A839_7B1D_CDAF,
            0x6E78_9E6A_A1B9_65F4,
            0x06C4_5D18_8009_454F,
            0xF88B_B8A8_724C_81EC
        ]
    );
    assert_eq!(word(0, u64::MAX), 0);
    assert_eq!(r(0, u64::MAX), -1.0);
    assert_eq!(r(0, 0), 0.766_621_6_f32);
    assert_eq!(r(0, 1), -0.136_944_06_f32);
    assert_eq!(r(0, 2), -0.947_132_47_f32);
    assert_eq!(r(0, 3), 0.941_763_9_f32);
}

#[test]
fn defaults_follow_the_specification() {
    let source = RandomSource::new(48_000.0, 0);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.output(), from_top24(0x6E_789E));
    assert_eq!(source.output(), -0.136_944_06_f32);

    let mut running = source;
    running.advance(Tick::free(24_000));
    assert_eq!(running.output(), from_top24(0x6E_789E));
    running.advance(Tick::free(24_001));
    assert_eq!(running.output(), from_top24(0x06_C45D));
    assert_eq!(running.output(), -0.947_132_47_f32);
    running.advance(Tick::free(48_000));
    assert_eq!(running.output(), from_top24(0xF8_8BB8));

    let mut gated = source;
    gated.advance(Tick::free(100_000));
    gated.gate_on(0.0);
    assert_eq!(gated.output(), from_top24(0x6E_789E));
}

#[test]
fn initial_output_is_the_value_at_cycle_zero_for_every_mode_and_polarity() {
    let tops: [(u64, u32, u32); 3] = [
        (0, 0xE2_20A8, 0x6E_789E),
        (u64::MAX, 0xE4_D971, 0xE9_9FF8),
        (12_345, 0x22_1182, 0x34_6EDC),
    ];
    for (seed, first, second) in tops {
        for polarity in [Polarity::Bipolar, Polarity::Unipolar] {
            let hold = make(
                48_000.0,
                seed,
                RandomMode::SampleHold,
                polarity,
                Rate::Hz(1.0),
            );
            let mut fresh_hold = RandomSource::new(48_000.0, seed);
            fresh_hold.set_polarity(polarity);
            assert_eq!(fresh_hold.output(), shape(polarity, from_top24(second)));
            assert_eq!(hold.output(), shape(polarity, from_top24(second)));

            let mut smooth = make(48_000.0, seed, RandomMode::Smooth, polarity, Rate::Hz(1.0));
            smooth.reset();
            assert_eq!(smooth.output(), shape(polarity, from_top24(first)));
        }
    }
}

#[test]
fn free_running_values_match_the_reference_model_for_any_chunking() {
    let sample_rates = [44_100.0f32, 48_000.0, 96_000.0, 22_050.5, 1_000.0];
    let rates = [0.0001f32, 0.37, 1.0, 7.3, 440.0, 12_000.0, 24_000.0, 1.0e9];
    for &sample_rate in &sample_rates {
        for &hz in &rates {
            for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
                for polarity in [Polarity::Bipolar, Polarity::Unipolar] {
                    for &seed in &SEEDS {
                        let mut source = make(sample_rate, seed, mode, polarity, Rate::Hz(hz));
                        let inc = increment(hz, sample_rate);
                        let mut turns = 0u64;
                        let mut rng = Rng(seed ^ hz.to_bits() as u64);
                        for _ in 0..40 {
                            let frames = match rng.below(6) {
                                0 => 0,
                                1 => 1,
                                2 => 32,
                                3 => rng.below(1_000) as u32,
                                4 => rng.below(200_000) as u32,
                                _ => rng.next() as u32,
                            };
                            turns = turns.wrapping_add(u64::from(frames) * inc);
                            let returned = source.advance(Tick::free(frames));
                            let expect = free_value(seed, mode, polarity, turns);
                            assert_eq!(
                                returned.to_bits(),
                                expect.to_bits(),
                                "sr {sample_rate} hz {hz} {mode:?} {polarity:?} seed {seed} frames {frames}"
                            );
                            assert_eq!(source.output().to_bits(), expect.to_bits());
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn free_running_values_equal_the_dsp_lfo_at_binary_exact_rates() {
    let sample_rate = 48_000.0f32;
    for &seed in &SEEDS {
        for hz in [750.0f32, 3_000.0, 12_000.0, 24_000.0, 50_000.0] {
            for (mode, shape_kind) in [
                (RandomMode::SampleHold, LfoShape::SampleHold),
                (RandomMode::Smooth, LfoShape::SmoothRandom),
            ] {
                for chunk in [1u32, 5, 32, 33, 480, 4_096] {
                    let mut lfo = Lfo::new(seed);
                    lfo.set_rate(hz, sample_rate);
                    let mut bipolar =
                        make(sample_rate, seed, mode, Polarity::Bipolar, Rate::Hz(hz));
                    let mut unipolar =
                        make(sample_rate, seed, mode, Polarity::Unipolar, Rate::Hz(hz));
                    let total = 100_000u32;
                    let mut done = 0u32;
                    while done < total {
                        let step = chunk.min(total - done);
                        done += step;
                        let reference = lfo.advance(step, shape_kind);
                        let a = bipolar.advance(Tick::free(step));
                        let b = unipolar.advance(Tick::free(step));
                        assert_eq!(
                            a.to_bits(),
                            reference.to_bits(),
                            "{seed} {hz} {mode:?} {chunk} {done}"
                        );
                        assert_eq!(
                            b,
                            (reference + 1.0) * 0.5,
                            "{seed} {hz} {mode:?} {chunk} {done}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn huge_advances_land_on_the_wrapped_integer_turn_position() {
    for &seed in &SEEDS {
        for (hz, steps) in [
            (1.0f32, [u32::MAX, 3, u32::MAX, 0, 17, u32::MAX - 5]),
            (777.7, [u32::MAX, 3, u32::MAX, 0, 17, u32::MAX - 5]),
            (24_000.0, [u32::MAX, 3, 0, 17, 1_000_000_000, 5]),
        ] {
            let inc = increment(hz, 48_000.0);
            let mut hold = make(
                48_000.0,
                seed,
                RandomMode::SampleHold,
                Polarity::Bipolar,
                Rate::Hz(hz),
            );
            let mut smooth = make(
                48_000.0,
                seed,
                RandomMode::Smooth,
                Polarity::Bipolar,
                Rate::Hz(hz),
            );
            let mut turns = 0u64;
            for frames in steps {
                turns = turns.wrapping_add(u64::from(frames) * inc);
                assert_eq!(
                    hold.advance(Tick::free(frames)).to_bits(),
                    free_value(seed, RandomMode::SampleHold, Polarity::Bipolar, turns).to_bits(),
                    "{seed} {hz} hold {frames}"
                );
                assert_eq!(
                    smooth.advance(Tick::free(frames)).to_bits(),
                    free_value(seed, RandomMode::Smooth, Polarity::Bipolar, turns).to_bits(),
                    "{seed} {hz} smooth {frames}"
                );
            }
        }
    }
}

#[test]
fn synced_hand_computed_points() {
    let hold = |beats: f64, period: f32| {
        let mut source = make(
            48_000.0,
            0,
            RandomMode::SampleHold,
            Polarity::Bipolar,
            Rate::Beats(period),
        );
        source.advance(Tick::new(32, beats))
    };
    let smooth = |beats: f64, period: f32| {
        let mut source = make(
            48_000.0,
            0,
            RandomMode::Smooth,
            Polarity::Bipolar,
            Rate::Beats(period),
        );
        source.advance(Tick::new(32, beats))
    };
    let a3 = from_top24(0xF8_8BB8);
    let a4 = from_top24(0x1B_3989);
    assert_eq!(hold(3.25, 1.0), a4);
    assert_eq!(hold(3.0, 1.0), a4);
    assert_eq!(hold(2.999_999, 1.0), a3);
    assert_eq!(smooth(3.0, 1.0), a3);
    assert_eq!(smooth(3.25, 1.0), a3 + (a4 - a3) * 0.156_25);
    assert_eq!(smooth(3.5, 1.0), a3 + (a4 - a3) * 0.5);
    assert_eq!(smooth(3.75, 1.0), a3 + (a4 - a3) * 0.843_75);
    assert_eq!(smooth(6.5, 2.0), a3 + (a4 - a3) * 0.156_25);
    assert_eq!(
        smooth(0.5, 2.0),
        from_top24(0xE2_20A8) + (from_top24(0x6E_789E) - from_top24(0xE2_20A8)) * 0.156_25
    );
}

#[test]
fn synced_positions_before_the_origin_wrap_the_index() {
    let mut hold = make(
        48_000.0,
        0,
        RandomMode::SampleHold,
        Polarity::Bipolar,
        Rate::Beats(1.0),
    );
    let mut smooth = make(
        48_000.0,
        0,
        RandomMode::Smooth,
        Polarity::Bipolar,
        Rate::Beats(1.0),
    );
    assert_eq!(hold.advance(Tick::new(32, -0.5)), from_top24(0xE2_20A8));
    assert_eq!(
        smooth.advance(Tick::new(32, -0.5)),
        -1.0 + (from_top24(0xE2_20A8) + 1.0) * 0.5
    );
    assert_eq!(hold.advance(Tick::new(32, -1.5)), -1.0);
    assert_eq!(
        smooth.advance(Tick::new(32, -1.5)),
        from_top24(0x33_6503) + (-1.0 - from_top24(0x33_6503)) * 0.5
    );
    assert_eq!(smooth.advance(Tick::new(32, -2.0)), from_top24(0x33_6503));
    assert_eq!(hold.advance(Tick::new(32, -1.0)), from_top24(0xE2_20A8));
}

#[test]
fn synced_values_are_a_function_of_the_final_position_only() {
    let mut rng = Rng(99);
    for &seed in &SEEDS {
        for period in [0.25f32, 0.5, 1.0, 2.0, 4.0, 16.0] {
            for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
                for polarity in [Polarity::Bipolar, Polarity::Unipolar] {
                    let mut source = make(44_100.0, seed, mode, polarity, Rate::Beats(period));
                    for _ in 0..60 {
                        let beats = (rng.below(8_001) as i64 - 4_000) as f64 / 64.0;
                        let frames = [0u32, 1, 32, 480, u32::MAX][rng.below(5) as usize];
                        let out = source.advance(Tick::new(frames, beats));
                        let (cycle, fraction) = beat_position(beats, 0.0, f64::from(period));
                        let expect = value(seed, mode, polarity, cycle, fraction);
                        assert_eq!(out.to_bits(), expect.to_bits(), "{seed} {period} {beats}");
                    }
                }
            }
        }
    }
}

#[test]
fn gate_on_replays_from_cycle_zero_in_free_running_mode() {
    for &seed in &SEEDS {
        for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
            let mut source = make(48_000.0, seed, mode, Polarity::Bipolar, Rate::Hz(2.0));
            let start = source.output();
            source.advance(Tick::free(100_003));
            source.gate_on(12.5);
            assert_eq!(source.output().to_bits(), start.to_bits());
            assert_eq!(
                source.output().to_bits(),
                value(seed, mode, Polarity::Bipolar, 0, 0.0).to_bits()
            );
            let out = source.advance(Tick::free(12_000));
            let turns = 12_000 * increment(2.0, 48_000.0);
            assert_eq!(
                out.to_bits(),
                free_value(seed, mode, Polarity::Bipolar, turns).to_bits()
            );
        }
    }
}

#[test]
fn gate_on_is_ignored_without_retrigger_and_works_again_when_re_enabled() {
    let mut gated = make(
        48_000.0,
        7,
        RandomMode::Smooth,
        Polarity::Bipolar,
        Rate::Hz(3.0),
    );
    let mut plain = gated;
    gated.set_retrigger(false);
    plain.set_retrigger(false);
    for step in [10_000u32, 777, 123_456] {
        gated.advance(Tick::free(step));
        plain.advance(Tick::free(step));
        gated.gate_on(f64::from(step));
        assert_eq!(gated, plain);
        assert_eq!(gated.output().to_bits(), plain.output().to_bits());
    }
    gated.set_retrigger(true);
    gated.gate_on(1.0);
    assert_eq!(
        gated.output().to_bits(),
        value(7, RandomMode::Smooth, Polarity::Bipolar, 0, 0.0).to_bits()
    );
    assert_ne!(gated.output().to_bits(), plain.output().to_bits());
}

#[test]
fn gate_on_moves_the_synced_origin_to_the_gate_position() {
    for &seed in &SEEDS {
        for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
            let mut source = make(48_000.0, seed, mode, Polarity::Unipolar, Rate::Beats(2.0));
            source.advance(Tick::new(32, 40.0));
            source.gate_on(10.0);
            assert_eq!(
                source.output().to_bits(),
                value(seed, mode, Polarity::Unipolar, 0, 0.0).to_bits()
            );
            for (beats, cycle, fraction) in [
                (10.0, 0u64, 0.0),
                (11.5, 0, 0.75),
                (12.0, 1, 0.0),
                (15.0, 2, 0.5),
                (9.0, u64::MAX, 0.5),
                (7.5, u64::MAX - 1, 0.75),
            ] {
                let out = source.advance(Tick::new(32, beats));
                assert_eq!(
                    out.to_bits(),
                    value(seed, mode, Polarity::Unipolar, cycle, fraction).to_bits(),
                    "{seed} {mode:?} {beats}"
                );
            }
        }
    }
}

#[test]
fn gate_on_with_non_finite_positions_stays_finite_and_in_range() {
    for beats in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e300,
        -1e300,
        f64::MAX,
        f64::MIN,
    ] {
        for rate in [
            Rate::Hz(5.0),
            Rate::Beats(1.0),
            Rate::Beats(f32::MIN_POSITIVE),
        ] {
            for polarity in [Polarity::Bipolar, Polarity::Unipolar] {
                let mut source = make(48_000.0, 3, RandomMode::Smooth, polarity, rate);
                source.gate_on(beats);
                assert!(in_range(&source), "{beats} {rate:?}");
                for frames in [0, 32, u32::MAX] {
                    source.advance(Tick::new(frames, beats));
                    assert!(in_range(&source), "{beats} {rate:?}");
                }
            }
        }
    }
}

#[test]
fn set_seed_recomputes_at_the_current_phase_without_restarting() {
    for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
        let mut source = make(48_000.0, 5, mode, Polarity::Bipolar, Rate::Hz(1.0));
        source.advance(Tick::free(48_000 * 2 + 14_400));
        let turns = (48_000u64 * 2 + 14_400) * increment(1.0, 48_000.0);
        assert_eq!(
            source.output().to_bits(),
            free_value(5, mode, Polarity::Bipolar, turns).to_bits()
        );
        source.set_seed(u64::MAX);
        assert_eq!(
            source.output().to_bits(),
            free_value(u64::MAX, mode, Polarity::Bipolar, turns).to_bits()
        );
        source.set_seed(0);
        assert_eq!(
            source.output().to_bits(),
            free_value(0, mode, Polarity::Bipolar, turns).to_bits()
        );
        let more = 20_000u64;
        let out = source.advance(Tick::free(more as u32));
        assert_eq!(
            out.to_bits(),
            free_value(
                0,
                mode,
                Polarity::Bipolar,
                turns + more * increment(1.0, 48_000.0)
            )
            .to_bits()
        );
        source.reset();
        assert_eq!(
            source.output().to_bits(),
            value(0, mode, Polarity::Bipolar, 0, 0.0).to_bits()
        );
    }
}

#[test]
fn set_seed_in_synced_mode_uses_the_current_position() {
    let mut source = make(
        48_000.0,
        1,
        RandomMode::Smooth,
        Polarity::Unipolar,
        Rate::Beats(1.0),
    );
    source.advance(Tick::new(32, 5.25));
    source.set_seed(12_345);
    assert_eq!(
        source.output().to_bits(),
        value(12_345, RandomMode::Smooth, Polarity::Unipolar, 5, 0.25).to_bits()
    );
    source.advance(Tick::new(0, 5.25));
    assert_eq!(
        source.output().to_bits(),
        value(12_345, RandomMode::Smooth, Polarity::Unipolar, 5, 0.25).to_bits()
    );
}

#[test]
fn mode_and_polarity_changes_keep_the_output_in_range_and_follow_the_model() {
    let mut source = RandomSource::new(48_000.0, 9);
    source.set_rate(Rate::Hz(3.0));
    let mut turns = 0u64;
    let inc = increment(3.0, 48_000.0);
    let mut mode = RandomMode::SampleHold;
    let mut polarity = Polarity::Bipolar;
    let mut rng = Rng(1);
    for _ in 0..400 {
        match rng.below(3) {
            0 => {
                mode = if rng.below(2) == 0 {
                    RandomMode::SampleHold
                } else {
                    RandomMode::Smooth
                };
                source.set_mode(mode);
            }
            1 => {
                polarity = if rng.below(2) == 0 {
                    Polarity::Unipolar
                } else {
                    Polarity::Bipolar
                };
                source.set_polarity(polarity);
                assert_eq!(source.polarity(), polarity);
            }
            _ => {
                let frames = rng.below(30_000) as u32;
                turns = turns.wrapping_add(u64::from(frames) * inc);
                source.advance(Tick::free(frames));
            }
        }
        assert!(in_range(&source));
        assert_eq!(
            source.output().to_bits(),
            free_value(9, mode, polarity, turns).to_bits()
        );
    }
}

#[test]
fn unipolar_output_never_leaves_zero_to_one_and_bipolar_never_leaves_minus_one_to_one() {
    for &seed in &SEEDS {
        for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
            for polarity in [Polarity::Unipolar, Polarity::Bipolar] {
                let mut source = make(48_000.0, seed, mode, polarity, Rate::Hz(24_000.0));
                for _ in 0..5_000 {
                    source.advance(Tick::free(1));
                    assert!(in_range(&source));
                }
            }
        }
    }
}

#[test]
fn reset_restores_the_construction_state_and_keeps_every_setting() {
    let mut a = make(
        48_000.0,
        77,
        RandomMode::Smooth,
        Polarity::Unipolar,
        Rate::Hz(5.0),
    );
    a.set_retrigger(false);
    a.set_seed(4_242);
    let mut fresh = make(
        48_000.0,
        4_242,
        RandomMode::Smooth,
        Polarity::Unipolar,
        Rate::Hz(5.0),
    );
    fresh.set_retrigger(false);
    a.advance(Tick::free(999_999));
    a.reset();
    assert_eq!(a, fresh);
    assert_eq!(
        a.output().to_bits(),
        value(4_242, RandomMode::Smooth, Polarity::Unipolar, 0, 0.0).to_bits()
    );
    a.gate_on(0.0);
    a.advance(Tick::free(100_000));
    let mut expected = fresh;
    expected.advance(Tick::free(100_000));
    assert_eq!(a.output().to_bits(), expected.output().to_bits());

    let mut synced = make(
        48_000.0,
        3,
        RandomMode::SampleHold,
        Polarity::Bipolar,
        Rate::Beats(0.5),
    );
    synced.gate_on(100.0);
    synced.advance(Tick::new(32, 105.0));
    synced.reset();
    assert_eq!(
        synced.output().to_bits(),
        value(3, RandomMode::SampleHold, Polarity::Bipolar, 0, 0.0).to_bits()
    );
    let out = synced.advance(Tick::new(32, 1.0));
    assert_eq!(
        out.to_bits(),
        value(3, RandomMode::SampleHold, Polarity::Bipolar, 2, 0.0).to_bits()
    );
}

#[test]
fn nan_rates_change_nothing_and_unusable_rates_stay_finite() {
    let mut reference = make(
        48_000.0,
        6,
        RandomMode::SampleHold,
        Polarity::Bipolar,
        Rate::Hz(9.0),
    );
    reference.advance(Tick::free(40_000));
    let mut source = reference;
    source.set_rate(Rate::Hz(f32::NAN));
    assert_eq!(source, reference);
    source.set_rate(Rate::Beats(f32::NAN));
    assert_eq!(source, reference);
    let mut other = reference;
    source.advance(Tick::free(123_456));
    other.advance(Tick::free(123_456));
    assert_eq!(source.output().to_bits(), other.output().to_bits());

    for rate in [
        Rate::Hz(f32::INFINITY),
        Rate::Hz(f32::NEG_INFINITY),
        Rate::Hz(-1.0),
        Rate::Hz(0.0),
        Rate::Hz(-0.0),
        Rate::Beats(f32::INFINITY),
        Rate::Beats(f32::NEG_INFINITY),
        Rate::Beats(-2.0),
        Rate::Beats(0.0),
        Rate::Hz(f32::MAX),
        Rate::Hz(f32::MIN_POSITIVE),
        Rate::Beats(f32::MAX),
        Rate::Beats(f32::MIN_POSITIVE),
    ] {
        let mut source = reference;
        source.set_rate(rate);
        assert!(in_range(&source), "{rate:?}");
        for tick in [
            Tick::new(0, 0.0),
            Tick::new(u32::MAX, 1e300),
            Tick::new(32, f64::NAN),
            Tick::new(7, -5.0),
        ] {
            source.advance(tick);
            assert!(in_range(&source), "{rate:?}");
        }
        source.gate_on(3.0);
        assert!(in_range(&source));
    }
}

#[test]
fn rates_above_half_the_sample_rate_run_at_half_the_sample_rate() {
    for hz in [24_000.0f32, 24_000.5, 1.0e6, f32::MAX] {
        let mut source = make(
            48_000.0,
            11,
            RandomMode::SampleHold,
            Polarity::Bipolar,
            Rate::Hz(hz),
        );
        let mut expected_cycles = 0u64;
        for _ in 0..50 {
            let out = source.advance(Tick::free(1));
            expected_cycles += 1;
            assert_eq!(
                out.to_bits(),
                value(
                    11,
                    RandomMode::SampleHold,
                    Polarity::Bipolar,
                    expected_cycles / 2,
                    ((expected_cycles % 2) as f64) * 0.5
                )
                .to_bits(),
                "{hz}"
            );
        }
    }
}

#[test]
fn a_stopped_source_holds_the_initial_value_for_free_running_zero_hz() {
    let mut source = make(
        48_000.0,
        8,
        RandomMode::Smooth,
        Polarity::Bipolar,
        Rate::Hz(0.0),
    );
    let start = source.output();
    for frames in [0, 1, 32, u32::MAX] {
        assert_eq!(
            source.advance(Tick::free(frames)).to_bits(),
            start.to_bits()
        );
    }
}

#[test]
fn block_partitions_never_change_the_free_running_result() {
    let total = 2_000_033u32;
    for &seed in &[0u64, 99, u64::MAX] {
        for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
            let mut whole = make(44_100.0, seed, mode, Polarity::Unipolar, Rate::Hz(37.3));
            whole.advance(Tick::free(total));
            for block in [1u32, 2, 3, 7, 32, 33, 64, 480, 1_000, 4_096, 65_537] {
                let mut parts = make(44_100.0, seed, mode, Polarity::Unipolar, Rate::Hz(37.3));
                let mut left = total;
                while left > 0 {
                    let step = left.min(block);
                    parts.advance(Tick::free(step));
                    left -= step;
                }
                assert_eq!(parts, whole, "{seed} {mode:?} {block}");
                assert_eq!(parts.output().to_bits(), whole.output().to_bits());
            }
            let mut uneven = make(44_100.0, seed, mode, Polarity::Unipolar, Rate::Hz(37.3));
            for step in [u32::MAX / 2, total, 0, 5] {
                uneven.advance(Tick::free(step));
            }
            let mut other = make(44_100.0, seed, mode, Polarity::Unipolar, Rate::Hz(37.3));
            other.advance(Tick::free(u32::MAX / 2));
            other.advance(Tick::free(total + 5));
            assert_eq!(uneven, other);
        }
    }
}

#[test]
fn synced_results_ignore_the_frame_counts_of_the_advance_calls() {
    for frames in [0u32, 1, 32, 123_456, u32::MAX] {
        let mut a = make(
            48_000.0,
            13,
            RandomMode::Smooth,
            Polarity::Bipolar,
            Rate::Beats(0.75),
        );
        let mut b = a;
        a.advance(Tick::new(frames, 17.3));
        b.advance(Tick::new(0, 3.1));
        b.advance(Tick::new(32, 17.3));
        assert_eq!(a.output().to_bits(), b.output().to_bits(), "{frames}");
    }
}

#[test]
fn random_operation_sequences_agree_with_a_free_running_reference_model() {
    for case in 0..24u64 {
        let mut rng = Rng(case * 7 + 1);
        let sample_rate = [48_000.0f32, 44_100.0, 96_000.0][rng.below(3) as usize];
        let mut seed = SEEDS[rng.below(6) as usize];
        let mut mode = RandomMode::SampleHold;
        let mut polarity = Polarity::Bipolar;
        let mut retrigger = true;
        let mut hz = 1.0f32;
        let mut turns = 0u64;
        let mut source = RandomSource::new(sample_rate, seed);
        for step in 0..300 {
            match rng.below(9) {
                0 => {
                    mode = [RandomMode::SampleHold, RandomMode::Smooth][rng.below(2) as usize];
                    source.set_mode(mode);
                }
                1 => {
                    polarity = [Polarity::Bipolar, Polarity::Unipolar][rng.below(2) as usize];
                    source.set_polarity(polarity);
                }
                2 => {
                    retrigger = rng.below(2) == 0;
                    source.set_retrigger(retrigger);
                }
                3 => {
                    seed = [rng.next(), 0, u64::MAX][rng.below(3) as usize];
                    source.set_seed(seed);
                }
                4 => {
                    hz = [0.1f32, 1.0, 3.7, 220.0, 24_000.0, 99_999.0][rng.below(6) as usize];
                    source.set_rate(Rate::Hz(hz));
                }
                5 => {
                    source.gate_on(rng.below(1_000) as f64 / 8.0);
                    if retrigger {
                        turns = 0;
                    }
                }
                6 => {
                    source.reset();
                    turns = 0;
                }
                _ => {
                    let frames = match rng.below(4) {
                        0 => 0,
                        1 => rng.below(64) as u32,
                        2 => rng.below(100_000) as u32,
                        _ => rng.next() as u32,
                    };
                    turns = turns.wrapping_add(u64::from(frames) * increment(hz, sample_rate));
                    source.advance(Tick::free(frames));
                }
            }
            assert!(in_range(&source));
            assert_eq!(
                source.output().to_bits(),
                free_value(seed, mode, polarity, turns).to_bits(),
                "case {case} step {step}"
            );
        }
    }
}

#[test]
fn random_operation_sequences_agree_with_a_synced_reference_model() {
    for case in 0..24u64 {
        let mut rng = Rng(case * 13 + 5);
        let mut seed = SEEDS[rng.below(6) as usize];
        let mut mode = RandomMode::Smooth;
        let mut polarity = Polarity::Unipolar;
        let mut retrigger = true;
        let mut period = 1.0f32;
        let mut origin = 0.0f64;
        let mut position = (0u64, 0.0f64);
        let mut source = make(48_000.0, seed, mode, polarity, Rate::Beats(period));
        for step in 0..300 {
            match rng.below(8) {
                0 => {
                    mode = [RandomMode::SampleHold, RandomMode::Smooth][rng.below(2) as usize];
                    source.set_mode(mode);
                }
                1 => {
                    polarity = [Polarity::Bipolar, Polarity::Unipolar][rng.below(2) as usize];
                    source.set_polarity(polarity);
                }
                2 => {
                    retrigger = rng.below(2) == 0;
                    source.set_retrigger(retrigger);
                }
                3 => {
                    seed = [rng.next(), 0, u64::MAX][rng.below(3) as usize];
                    source.set_seed(seed);
                }
                4 => {
                    period = [0.25f32, 0.5, 1.0, 2.0, 8.0][rng.below(5) as usize];
                    source.set_rate(Rate::Beats(period));
                }
                5 => {
                    let beats = (rng.below(2_001) as i64 - 1_000) as f64 / 16.0;
                    source.gate_on(beats);
                    if retrigger {
                        origin = beats;
                        position = (0, 0.0);
                    }
                }
                6 => {
                    source.reset();
                    origin = 0.0;
                    position = (0, 0.0);
                }
                _ => {
                    let beats = (rng.below(4_001) as i64 - 2_000) as f64 / 16.0;
                    let frames = [0u32, 32, u32::MAX][rng.below(3) as usize];
                    position = beat_position(beats, origin, f64::from(period));
                    source.advance(Tick::new(frames, beats));
                }
            }
            assert!(in_range(&source));
            assert_eq!(
                source.output().to_bits(),
                value(seed, mode, polarity, position.0, position.1).to_bits(),
                "case {case} step {step}"
            );
        }
    }
}

#[test]
fn identical_histories_give_bit_identical_results_and_distinct_seeds_diverge() {
    let drive = |seed: u64| {
        let mut source = make(
            48_000.0,
            seed,
            RandomMode::Smooth,
            Polarity::Unipolar,
            Rate::Hz(11.0),
        );
        let mut bits = Vec::new();
        for frames in [1u32, 32, 480, 5_000, 70_000] {
            bits.push(source.advance(Tick::free(frames)).to_bits());
            source.gate_on(0.0);
            bits.push(source.output().to_bits());
        }
        bits
    };
    assert_eq!(drive(1), drive(1));
    assert_ne!(drive(1), drive(2));
    assert_ne!(drive(0), drive(u64::MAX));
}

#[test]
fn the_source_is_a_plain_value_type() {
    fn plain<T: Clone + Copy + std::fmt::Debug + PartialEq>() {}
    plain::<RandomSource>();
    plain::<RandomMode>();
    let mut a = RandomSource::new(48_000.0, 1);
    let b = a;
    assert_eq!(a, b);
    a.advance(Tick::free(100_000));
    assert_ne!(a, b);
    assert_eq!(b.output(), RandomSource::new(48_000.0, 1).output());
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    for sample_rate in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.0] {
        for mode in [RandomMode::SampleHold, RandomMode::Smooth] {
            let mut source = make(sample_rate, 1, mode, Polarity::Bipolar, Rate::Hz(37.5));
            let mut wanted = make(48_000.0, 1, mode, Polarity::Bipolar, Rate::Hz(37.5));
            assert_eq!(source, wanted, "{sample_rate} {mode:?}");
            let inc = increment(37.5, 48_000.0);
            let mut turns = 0u64;
            for frames in [1u32, 100, 48_000, 123_456] {
                turns = turns.wrapping_add(u64::from(frames) * inc);
                let got = source.advance(Tick::free(frames));
                assert_eq!(
                    got.to_bits(),
                    free_value(1, mode, Polarity::Bipolar, turns).to_bits(),
                    "{sample_rate} {mode:?} {frames}"
                );
                assert_eq!(got, wanted.advance(Tick::free(frames)));
            }
        }
    }
}

#[test]
fn extreme_usable_sample_rates_are_accepted() {
    for sample_rate in [f32::MIN_POSITIVE, 1.0, 8_000.0, 768_000.0, f32::MAX] {
        let mut source = RandomSource::new(sample_rate, 1);
        assert!(in_range(&source));
        source.advance(Tick::free(u32::MAX));
        assert!(in_range(&source));
    }
}

#[test]
fn setters_and_processing_never_touch_the_heap() {
    let mut source = RandomSource::new(48_000.0, 5);
    let mut sum = 0.0f32;
    let events = common::heap_events(|| {
        for i in 0..20_000u32 {
            source.set_mode(if i % 3 == 0 {
                RandomMode::Smooth
            } else {
                RandomMode::SampleHold
            });
            source.set_polarity(if i % 2 == 0 {
                Polarity::Unipolar
            } else {
                Polarity::Bipolar
            });
            source.set_retrigger(i % 5 != 0);
            source.set_seed(u64::from(i) * 0x1234_5678_9ABC);
            source.set_rate(if i % 7 < 3 {
                Rate::Hz(0.5 + (i % 100) as f32)
            } else if i % 7 < 6 {
                Rate::Beats(0.25 + (i % 8) as f32)
            } else {
                Rate::Hz(f32::NAN)
            });
            if i % 11 == 0 {
                source.gate_on(f64::from(i) / 4.0);
            }
            if i % 4999 == 0 {
                source.reset();
            }
            sum += source.advance(Tick::new(32 + i % 5, f64::from(i) * 0.125));
        }
        sum += source.advance(Tick::new(u32::MAX, 1e9));
        sum += source.advance(Tick::free(0));
    });
    assert_eq!(events, 0);
    assert!(sum.is_finite());
}
