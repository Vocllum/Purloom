mod common;

use purloom_devices::modulator::{LfoSource, LfoWave, Polarity, Rate, Tick};
use purloom_dsp::{Lfo, LfoShape};

const SR: f32 = 48_000.0;
const TURN: f64 = 4_294_967_296.0;
const WAVES: [LfoWave; 5] = [
    LfoWave::Sine,
    LfoWave::Triangle,
    LfoWave::SawUp,
    LfoWave::SawDown,
    LfoWave::Square,
];
const POLARITIES: [Polarity; 2] = [Polarity::Bipolar, Polarity::Unipolar];

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.next() as usize % items.len()]
    }
}

fn increment(hz: f32, sample_rate: f32) -> u64 {
    if hz.is_finite() && hz > 0.0 {
        ((f64::from(hz) / f64::from(sample_rate)).min(0.5) * TURN).round() as u64
    } else {
        0
    }
}

fn shape(wave: LfoWave, t: f64) -> f64 {
    match wave {
        LfoWave::Sine => (std::f64::consts::TAU * t).sin(),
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

fn near_jump(wave: LfoWave, t: f64) -> bool {
    let near = |x: f64| (t - x).abs() < 1e-5 && t != x;
    match wave {
        LfoWave::SawUp | LfoWave::SawDown => near(0.0) || near(1.0),
        LfoWave::Square => near(0.0) || near(0.5) || near(1.0),
        _ => false,
    }
}

fn value_at(wave: LfoWave, polarity: Polarity, fraction: f64, offset: f32) -> Option<f64> {
    let t = (fraction + f64::from(offset.rem_euclid(1.0))).rem_euclid(1.0);
    if near_jump(wave, t) {
        return None;
    }
    let bipolar = shape(wave, t);
    Some(match polarity {
        Polarity::Bipolar => bipolar,
        Polarity::Unipolar => (bipolar + 1.0) * 0.5,
    })
}

fn check(actual: f32, expected: Option<f64>, tolerance: f64, context: &str) {
    if let Some(expected) = expected {
        assert!(
            (f64::from(actual) - expected).abs() <= tolerance,
            "{context}: actual {actual} expected {expected}"
        );
    }
}

fn assert_valid(source: &LfoSource, context: &str) {
    let output = source.output();
    assert!(output.is_finite(), "{context}: {output}");
    assert_eq!(source.polarity().clamp(output), output, "{context}");
}

fn dsp_shape(wave: LfoWave) -> LfoShape {
    match wave {
        LfoWave::Sine => LfoShape::Sine,
        LfoWave::Triangle => LfoShape::Triangle,
        LfoWave::SawUp => LfoShape::SawUp,
        LfoWave::SawDown => LfoShape::SawDown,
        LfoWave::Square => LfoShape::Square,
    }
}

fn fraction_of(turns: u64) -> f64 {
    (turns & 0xFFFF_FFFF) as f64 / TURN
}

fn total_turns(total_frames: u128, hz: f32, sample_rate: f32) -> u64 {
    (total_frames * u128::from(increment(hz, sample_rate))) as u64
}

struct Reference {
    sample_rate: f32,
    hz: f32,
    wave: LfoWave,
    polarity: Polarity,
    offset: f32,
    turns: u64,
}

impl Reference {
    fn advance(&mut self, frames: u32) {
        self.turns = self
            .turns
            .wrapping_add(u64::from(frames) * increment(self.hz, self.sample_rate));
    }

    fn expected(&self) -> Option<f64> {
        value_at(
            self.wave,
            self.polarity,
            fraction_of(self.turns),
            self.offset,
        )
    }
}

fn configured(
    sample_rate: f32,
    wave: LfoWave,
    polarity: Polarity,
    rate: Rate,
    offset: f32,
) -> LfoSource {
    let mut source = LfoSource::new(sample_rate);
    source.set_wave(wave);
    source.set_polarity(polarity);
    source.set_rate(rate);
    source.set_phase_offset(offset);
    source.advance(Tick::free(0));
    source
}

fn eighth_table(wave: LfoWave) -> [f64; 8] {
    let s = std::f64::consts::FRAC_1_SQRT_2;
    match wave {
        LfoWave::Sine => [0.0, s, 1.0, s, 0.0, -s, -1.0, -s],
        LfoWave::Triangle => [0.0, 0.5, 1.0, 0.5, 0.0, -0.5, -1.0, -0.5],
        LfoWave::SawUp => [-1.0, -0.75, -0.5, -0.25, 0.0, 0.25, 0.5, 0.75],
        LfoWave::SawDown => [1.0, 0.75, 0.5, 0.25, 0.0, -0.25, -0.5, -0.75],
        LfoWave::Square => [1.0, 1.0, 1.0, 1.0, -1.0, -1.0, -1.0, -1.0],
    }
}

fn map(polarity: Polarity, bipolar: f64) -> f64 {
    match polarity {
        Polarity::Bipolar => bipolar,
        Polarity::Unipolar => (bipolar + 1.0) * 0.5,
    }
}

#[test]
fn unusable_sample_rates_count_as_48_khz() {
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -0.0,
        -1.0,
        -48_000.0,
    ] {
        assert_eq!(LfoSource::new(bad), LfoSource::new(SR), "{bad}");
        let mut source = LfoSource::new(bad);
        let mut reference = Reference {
            sample_rate: SR,
            hz: 1.0,
            wave: LfoWave::Sine,
            polarity: Polarity::Bipolar,
            offset: 0.0,
            turns: 0,
        };
        for frames in [1u32, 4_800, 12_345] {
            reference.advance(frames);
            let got = source.advance(Tick::free(frames));
            check(got, reference.expected(), 2e-6, &format!("{bad} {frames}"));
        }
    }
}

#[test]
fn extreme_usable_sample_rates_are_accepted() {
    for good in [1.0, 44_100.0, 192_000.0, f32::MIN_POSITIVE, f32::MAX] {
        let mut source = LfoSource::new(good);
        for _ in 0..10 {
            source.advance(Tick::free(u32::MAX));
            assert_valid(&source, "extreme sample rate");
        }
    }
}

#[test]
fn defaults_are_bipolar_sine_at_one_hz_with_retrigger() {
    let mut source = LfoSource::new(SR);
    assert_eq!(source.polarity(), Polarity::Bipolar);
    assert_eq!(source.output(), 0.0);
    let mut reference = Reference {
        sample_rate: SR,
        hz: 1.0,
        wave: LfoWave::Sine,
        polarity: Polarity::Bipolar,
        offset: 0.0,
        turns: 0,
    };
    reference.advance(12_000);
    let out = source.advance(Tick::free(12_000));
    check(out, reference.expected(), 1e-6, "quarter second");
    assert!((out - 1.0).abs() < 1e-5);
    source.advance(Tick::free(30_000));
    source.gate_on(3.0);
    assert_eq!(source.output(), 0.0);
    let out = source.advance(Tick::free(12_000));
    check(out, reference.expected(), 1e-6, "after default retrigger");
    let mut half = LfoSource::new(SR);
    let out = half.advance(Tick::free(24_000));
    assert!(out.abs() < 1e-3, "{out}");
}

#[test]
fn initial_output_after_reset_is_the_shape_at_phase_zero() {
    let expected_bipolar = [0.0, 0.0, -1.0, 1.0, 1.0];
    for polarity in POLARITIES {
        for (wave, bipolar) in WAVES.into_iter().zip(expected_bipolar) {
            let mut source = LfoSource::new(SR);
            source.set_wave(wave);
            source.set_polarity(polarity);
            source.advance(Tick::free(7_777));
            source.reset();
            let expected = map(polarity, bipolar);
            assert!(
                (f64::from(source.output()) - expected).abs() < 1e-6,
                "{wave:?} {polarity:?} {}",
                source.output()
            );
            let recomputed = source.advance(Tick::free(0));
            assert!((f64::from(recomputed) - expected).abs() < 1e-6);
        }
    }
}

#[test]
fn eighth_turn_reference_points_for_every_wave_and_polarity() {
    for polarity in POLARITIES {
        for wave in WAVES {
            let table = eighth_table(wave);
            let mut source = LfoSource::new(SR);
            source.set_wave(wave);
            source.set_polarity(polarity);
            source.set_rate(Rate::Hz(6_000.0));
            source.reset();
            let first = f64::from(source.output());
            assert!((first - map(polarity, table[0])).abs() < 1e-6, "{wave:?}");
            for step in 1..=24usize {
                let out = source.advance(Tick::free(1));
                let expected = map(polarity, table[step % 8]);
                assert!(
                    (f64::from(out) - expected).abs() < 1e-6,
                    "{wave:?} {polarity:?} step {step}: {out} vs {expected}"
                );
                assert_eq!(out.to_bits(), source.output().to_bits());
            }
        }
    }
}

#[test]
fn free_running_matches_an_independent_integer_phase_model() {
    let rates: [(f32, f32); 7] = [
        (48_000.0, 0.37),
        (44_100.0, 5.5),
        (96_000.0, 13.7),
        (48_000.0, 1_000.0),
        (22_050.0, 11_025.0),
        (48_000.0, 1.0e9),
        (48_000.0, 0.001),
    ];
    let offsets = [0.0f32, 0.25, 0.3, -0.1, 1.75];
    let frame_choices = [0u32, 1, 7, 32, 33, 480, 4_096, 100_000, u32::MAX];
    let mut lcg = Lcg(0x5EED);
    for wave in WAVES {
        for polarity in POLARITIES {
            for (sample_rate, hz) in rates {
                for offset in offsets {
                    let mut source = configured(sample_rate, wave, polarity, Rate::Hz(hz), offset);
                    let mut reference = Reference {
                        sample_rate,
                        hz,
                        wave,
                        polarity,
                        offset,
                        turns: 0,
                    };
                    for step in 0..120 {
                        let frames = lcg.pick(&frame_choices);
                        reference.advance(frames);
                        let out = source.advance(Tick::free(frames));
                        check(
                            out,
                            reference.expected(),
                            2e-6,
                            &format!("{wave:?} {polarity:?} {sample_rate} {hz} {offset} {step}"),
                        );
                        assert_valid(&source, "model sweep");
                    }
                }
            }
        }
    }
}

#[test]
fn bipolar_output_matches_purloom_dsp_lfo_at_binary_exact_rates() {
    let rates: [(f32, f32); 6] = [
        (48_000.0, 750.0),
        (96_000.0, 1_500.0),
        (32_768.0, 64.0),
        (48_000.0, 12_000.0),
        (48_000.0, 24_000.0),
        (48_000.0, 1.0e9),
    ];
    let frame_choices = [0u32, 1, 2, 31, 32, 480, 4_096, 65_537];
    let mut lcg = Lcg(99);
    for wave in WAVES {
        for (sample_rate, hz) in rates {
            let mut source = LfoSource::new(sample_rate);
            source.set_wave(wave);
            source.set_rate(Rate::Hz(hz));
            let mut unipolar = LfoSource::new(sample_rate);
            unipolar.set_wave(wave);
            unipolar.set_polarity(Polarity::Unipolar);
            unipolar.set_rate(Rate::Hz(hz));
            let mut dsp = Lfo::new(0);
            dsp.set_rate(hz, sample_rate);
            for step in 0..300 {
                let frames = lcg.pick(&frame_choices);
                let expected = dsp.advance(frames, dsp_shape(wave));
                let got = source.advance(Tick::free(frames));
                assert!(
                    (got - expected).abs() <= 1e-6,
                    "{wave:?} {sample_rate} {hz} step {step} frames {frames}: {got} vs {expected}"
                );
                let got_unipolar = unipolar.advance(Tick::free(frames));
                assert!(
                    (got_unipolar - (expected + 1.0) * 0.5).abs() <= 1e-6,
                    "{wave:?} unipolar step {step}"
                );
            }
        }
    }
}

#[test]
fn block_partitions_do_not_change_free_running_results() {
    let sample_rate = 44_100.0;
    let hz = 3.7;
    let total: u64 = 1_234_567;
    let mut partitions: Vec<Vec<u32>> = Vec::new();
    for sizes in [
        vec![total as u32],
        vec![1],
        vec![32],
        vec![64],
        vec![441],
        vec![512],
        vec![4_096],
        vec![0, 1, 3, 0, 997, 31, 32, 33],
    ] {
        let mut remaining = total;
        let mut chunks = Vec::new();
        'fill: loop {
            for &size in &sizes {
                let take = u64::from(size).min(remaining);
                chunks.push(take as u32);
                remaining -= take;
                if remaining == 0 {
                    break 'fill;
                }
            }
        }
        partitions.push(chunks);
    }
    for wave in WAVES {
        let reference_turns = total_turns(u128::from(total), hz, sample_rate);
        let expected = value_at(wave, Polarity::Unipolar, fraction_of(reference_turns), 0.3);
        let mut first_bits = None;
        for chunks in &partitions {
            let mut source = configured(sample_rate, wave, Polarity::Unipolar, Rate::Hz(hz), 0.3);
            let mut last = source.output();
            for &frames in chunks {
                last = source.advance(Tick::new(frames, 42.0));
            }
            check(last, expected, 2e-6, "partition vs closed form");
            let bits = last.to_bits();
            assert_eq!(*first_bits.get_or_insert(bits), bits, "{wave:?}");
        }
    }
}

#[test]
fn block_partitions_with_maximum_frame_counts_agree() {
    let big = u32::MAX;
    let totals: u128 = 2 * u128::from(big) + 10;
    let splits: [&[u32]; 4] = [
        &[big, big, 10],
        &[10, big, big],
        &[big, 5, big, 5],
        &[5, 0, big, 0, 5, big],
    ];
    for wave in WAVES {
        for hz in [0.37f32, 1_000.0, 1.0e9] {
            let expected = value_at(
                wave,
                Polarity::Bipolar,
                fraction_of(total_turns(totals, hz, SR)),
                0.0,
            );
            for split in splits {
                let mut source = configured(SR, wave, Polarity::Bipolar, Rate::Hz(hz), 0.0);
                let mut last = 0.0;
                for &frames in split {
                    last = source.advance(Tick::free(frames));
                }
                check(last, expected, 2e-6, &format!("{wave:?} {hz} {split:?}"));
            }
        }
    }
}

#[test]
fn beats_mode_depends_only_on_the_final_beat_position() {
    let junk = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1.0e300,
        -1.0e300,
        5.0,
        -3.25,
        0.0,
        f64::MAX,
        f64::MIN,
    ];
    let frame_choices = [0u32, 1, 17, 32, u32::MAX];
    let mut lcg = Lcg(7);
    for wave in WAVES {
        for final_beats in [17.375f64, 2.0, 0.0, -5.5, 1_000_003.125] {
            let mut source = configured(SR, wave, Polarity::Bipolar, Rate::Beats(4.0), 0.125);
            source.gate_on(2.0);
            let mut outputs = Vec::new();
            for trial in 0..6 {
                for _ in 0..trial * 3 {
                    source.advance(Tick::new(lcg.pick(&frame_choices), lcg.pick(&junk)));
                }
                outputs.push(source.advance(Tick::new(lcg.pick(&frame_choices), final_beats)));
            }
            let fraction = ((final_beats - 2.0) / 4.0).rem_euclid(1.0);
            let expected = value_at(wave, Polarity::Bipolar, fraction, 0.125);
            let first = outputs[0];
            for out in outputs {
                check(out, expected, 2e-6, &format!("{wave:?} {final_beats}"));
                assert_eq!(out.to_bits(), first.to_bits());
            }
        }
    }
}

#[test]
fn beats_mode_reference_points() {
    let mut sine = LfoSource::new(SR);
    sine.set_rate(Rate::Beats(2.0));
    for (beats, expected) in [
        (0.5, 1.0),
        (1.5, -1.0),
        (2.0, 0.0),
        (-0.5, -1.0),
        (-2.0, 0.0),
        (2.5, 1.0),
    ] {
        let out = sine.advance(Tick::new(0, beats));
        assert!((out - expected).abs() < 1e-6, "{beats}: {out}");
    }
    let mut saw = LfoSource::new(SR);
    saw.set_wave(LfoWave::SawUp);
    saw.set_rate(Rate::Beats(2.0));
    for (beats, expected) in [
        (0.5, -0.5),
        (1.0, 0.0),
        (1.5, 0.5),
        (2.0, -1.0),
        (-0.5, 0.5),
        (-2.0, -1.0),
        (1_000_000.5, -0.5),
    ] {
        let out = saw.advance(Tick::new(0, beats));
        assert!((out - expected).abs() < 1e-6, "{beats}: {out}");
    }
    let mut quarter = LfoSource::new(SR);
    quarter.set_wave(LfoWave::SawDown);
    quarter.set_polarity(Polarity::Unipolar);
    quarter.set_rate(Rate::Beats(1.0));
    let out = quarter.advance(Tick::new(0, 0.75));
    assert!((out - 0.25).abs() < 1e-6, "{out}");
}

#[test]
fn beats_mode_ignores_frame_counts_and_gate_sets_the_origin() {
    for frames in [0, 1, 32, u32::MAX] {
        let mut source = LfoSource::new(SR);
        source.set_wave(LfoWave::SawUp);
        source.set_rate(Rate::Beats(2.0));
        let out = source.advance(Tick::new(frames, 0.5));
        assert!((out + 0.5).abs() < 1e-6, "{frames}: {out}");
    }
    let mut source = LfoSource::new(SR);
    source.set_wave(LfoWave::SawUp);
    source.set_rate(Rate::Beats(2.0));
    source.gate_on(10.0);
    assert!((source.output() + 1.0).abs() < 1e-6);
    let out = source.advance(Tick::new(5, 10.5));
    assert!((out + 0.5).abs() < 1e-6, "{out}");
    let out = source.advance(Tick::new(5, 11.0));
    assert!(out.abs() < 1e-6, "{out}");
    let out = source.advance(Tick::new(5, 9.0));
    assert!(out.abs() < 1e-6, "{out}");
    let out = source.advance(Tick::new(5, 9.5));
    assert!((out - 0.5).abs() < 1e-6, "{out}");
    source.gate_on(f64::NAN);
    assert_valid(&source, "nan gate");
    source.gate_on(f64::INFINITY);
    assert_valid(&source, "inf gate");
    source.gate_on(f64::NEG_INFINITY);
    assert_valid(&source, "neg inf gate");
}

#[test]
fn hz_mode_ignores_tick_beats() {
    for beats in [0.0, 12_345.678, f64::NAN, f64::INFINITY, -1.0e300] {
        let mut with_beats =
            configured(SR, LfoWave::Triangle, Polarity::Bipolar, Rate::Hz(7.0), 0.0);
        let mut free = with_beats;
        for frames in [100, 0, 4_000, u32::MAX, 31] {
            let a = with_beats.advance(Tick::new(frames, beats));
            let b = free.advance(Tick::free(frames));
            assert_eq!(a.to_bits(), b.to_bits(), "{beats}");
        }
    }
}

#[test]
fn gate_on_restarts_phase_at_the_offset_in_hz_mode() {
    for polarity in POLARITIES {
        for wave in WAVES {
            for offset in [0.0f32, 0.25, 0.3, -0.125] {
                for beats in [0.0, 5.5, f64::NAN, f64::INFINITY, -1.0e300, f64::MAX] {
                    let mut source = configured(SR, wave, polarity, Rate::Hz(6_000.0), offset);
                    source.advance(Tick::free(12_345));
                    source.gate_on(beats);
                    let mut reference = Reference {
                        sample_rate: SR,
                        hz: 6_000.0,
                        wave,
                        polarity,
                        offset,
                        turns: 0,
                    };
                    check(
                        source.output(),
                        reference.expected(),
                        2e-6,
                        &format!("gate output {wave:?} {offset}"),
                    );
                    for step in 1..=12 {
                        reference.advance(1);
                        let out = source.advance(Tick::free(1));
                        check(
                            out,
                            reference.expected(),
                            2e-6,
                            &format!("after gate {wave:?} {offset} step {step}"),
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn retrigger_off_turns_gate_on_into_a_no_op() {
    let mut source = configured(
        SR,
        LfoWave::SawUp,
        Polarity::Bipolar,
        Rate::Hz(6_000.0),
        0.0,
    );
    source.set_retrigger(false);
    source.advance(Tick::free(3));
    let before = source.output();
    let snapshot = source;
    source.gate_on(1.0);
    source.gate_on(f64::NAN);
    assert_eq!(source, snapshot);
    assert_eq!(source.output().to_bits(), before.to_bits());
    let out = source.advance(Tick::free(1));
    assert!((out - 0.0).abs() < 1e-6, "{out}");

    let mut beats = LfoSource::new(SR);
    beats.set_wave(LfoWave::SawUp);
    beats.set_rate(Rate::Beats(4.0));
    beats.set_retrigger(false);
    beats.gate_on(100.5);
    let out = beats.advance(Tick::new(0, 101.5));
    assert!((out - (2.0 * 0.375 - 1.0)).abs() < 1e-6, "{out}");
    beats.set_retrigger(true);
    beats.gate_on(100.5);
    let out = beats.advance(Tick::new(0, 101.5));
    assert!((out - (2.0 * 0.25 - 1.0)).abs() < 1e-6, "{out}");
    beats.set_retrigger(false);
    beats.gate_on(50.25);
    let out = beats.advance(Tick::new(0, 101.5));
    assert!((out - (2.0 * 0.25 - 1.0)).abs() < 1e-6, "{out}");
}

#[test]
fn phase_offset_wraps_finite_values_and_ignores_non_finite_ones() {
    let mut source = LfoSource::new(SR);
    source.set_wave(LfoWave::SawUp);
    for (offset, expected) in [
        (0.25f32, -0.5f32),
        (1.25, -0.5),
        (-0.75, -0.5),
        (0.5, 0.0),
        (2.5, 0.0),
        (-3.5, 0.0),
        (0.75, 0.5),
        (-0.25, 0.5),
        (1.0e9, -1.0),
        (-1.0e9, -1.0),
        (f32::MAX, -1.0),
        (f32::MIN, -1.0),
    ] {
        source.set_phase_offset(offset);
        let out = source.advance(Tick::free(0));
        assert!((out - expected).abs() < 1e-6, "offset {offset}: {out}");
    }
    source.set_phase_offset(0.25);
    for ignored in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        source.set_phase_offset(ignored);
        let out = source.advance(Tick::free(0));
        assert!((out + 0.5).abs() < 1e-6, "{ignored}: {out}");
        assert_valid(&source, "ignored offset");
    }
}

#[test]
fn phase_offset_adds_to_the_running_phase_and_wraps() {
    let mut source = configured(
        SR,
        LfoWave::SawUp,
        Polarity::Bipolar,
        Rate::Hz(6_000.0),
        0.0,
    );
    source.set_phase_offset(0.5);
    for (step, expected) in [
        (0usize, 0.0f32),
        (1, 0.25),
        (2, 0.5),
        (3, 0.75),
        (4, -1.0),
        (5, -0.75),
    ] {
        if step > 0 {
            source.advance(Tick::free(1));
        }
        let out = source.advance(Tick::free(0));
        assert!((out - expected).abs() < 1e-6, "step {step}: {out}");
    }
}

#[test]
fn rate_setter_ignores_nan_stops_on_unusable_values_and_clamps_extremes() {
    let mut source = configured(
        SR,
        LfoWave::SawUp,
        Polarity::Bipolar,
        Rate::Hz(6_000.0),
        0.0,
    );
    source.set_rate(Rate::Hz(f32::NAN));
    let out = source.advance(Tick::free(1));
    assert!((out + 0.75).abs() < 1e-6, "NaN hz must be ignored: {out}");
    source.set_rate(Rate::Beats(f32::NAN));
    let out = source.advance(Tick::free(1));
    assert!((out + 0.5).abs() < 1e-6, "NaN beats must be ignored: {out}");

    for unusable in [
        Rate::Hz(0.0),
        Rate::Hz(-3.0),
        Rate::Hz(f32::MIN_POSITIVE / 1.0e20),
        Rate::Hz(f32::MIN_POSITIVE),
        Rate::Hz(-f32::MAX),
        Rate::Hz(f32::NEG_INFINITY),
    ] {
        let mut stopped = configured(
            SR,
            LfoWave::SawUp,
            Polarity::Bipolar,
            Rate::Hz(6_000.0),
            0.0,
        );
        stopped.advance(Tick::free(3));
        let held = stopped.output();
        stopped.set_rate(unusable);
        for frames in [1, 1_000, u32::MAX] {
            let out = stopped.advance(Tick::free(frames));
            assert_eq!(out.to_bits(), held.to_bits(), "{unusable:?}");
        }
        stopped.set_rate(Rate::Hz(6_000.0));
        let out = stopped.advance(Tick::free(1));
        assert!((out - 0.0).abs() < 1e-6, "resume after {unusable:?}: {out}");
    }

    for unusable in [Rate::Beats(0.0), Rate::Beats(-1.0), Rate::Beats(-f32::MAX)] {
        let mut stopped = configured(SR, LfoWave::SawUp, Polarity::Bipolar, Rate::Beats(2.0), 0.0);
        let held = stopped.advance(Tick::new(0, 0.5));
        stopped.set_rate(unusable);
        for beats in [0.75, 3.0, -9.0] {
            let out = stopped.advance(Tick::new(100, beats));
            assert_eq!(out.to_bits(), held.to_bits(), "{unusable:?}");
        }
    }

    for huge in [1.0e30f32, f32::MAX, 24_000.0, 1.0e9] {
        let mut clamped = configured(SR, LfoWave::SawUp, Polarity::Bipolar, Rate::Hz(huge), 0.0);
        let out = clamped.advance(Tick::free(1));
        assert!(out.abs() < 1e-6, "{huge}: {out}");
        let out = clamped.advance(Tick::free(1));
        assert!((out + 1.0).abs() < 1e-6, "{huge}: {out}");
        let out = clamped.advance(Tick::free(3));
        assert!(out.abs() < 1e-6, "{huge}: {out}");
    }

    let mut infinite = configured(
        SR,
        LfoWave::SawUp,
        Polarity::Bipolar,
        Rate::Hz(f32::INFINITY),
        0.0,
    );
    for _ in 0..8 {
        infinite.advance(Tick::free(u32::MAX));
        assert_valid(&infinite, "infinite hz");
    }
    let mut infinite_beats = configured(
        SR,
        LfoWave::SawUp,
        Polarity::Bipolar,
        Rate::Beats(f32::INFINITY),
        0.0,
    );
    for beats in [0.0, 1.0, f64::NAN, 1.0e300] {
        infinite_beats.advance(Tick::new(7, beats));
        assert_valid(&infinite_beats, "infinite beats");
    }
}

#[test]
fn changing_hz_rate_continues_from_the_current_phase() {
    let mut source = configured(
        SR,
        LfoWave::SawUp,
        Polarity::Bipolar,
        Rate::Hz(6_000.0),
        0.0,
    );
    source.advance(Tick::free(2));
    source.set_rate(Rate::Hz(12_000.0));
    let out = source.advance(Tick::free(1));
    assert!(out.abs() < 1e-6, "{out}");
    source.set_rate(Rate::Hz(1_500.0));
    let out = source.advance(Tick::free(2));
    assert!((out - 0.125).abs() < 1e-6, "{out}");
}

#[test]
fn polarity_switch_remaps_the_current_value_and_stays_in_range() {
    for wave in WAVES {
        let mut source = configured(SR, wave, Polarity::Bipolar, Rate::Hz(6_000.0), 0.0);
        source.set_phase_offset(0.0625);
        source.advance(Tick::free(5));
        let t = (5.0 / 8.0 + 0.0625f64).rem_euclid(1.0);
        let bipolar = shape(wave, t);
        source.set_polarity(Polarity::Unipolar);
        assert_eq!(source.polarity(), Polarity::Unipolar);
        assert_valid(&source, "after switching to unipolar");
        assert!(
            (f64::from(source.output()) - (bipolar + 1.0) * 0.5).abs() < 1e-6,
            "{wave:?}: {} vs {}",
            source.output(),
            (bipolar + 1.0) * 0.5
        );
        source.set_polarity(Polarity::Bipolar);
        assert_eq!(source.polarity(), Polarity::Bipolar);
        assert_valid(&source, "after switching to bipolar");
        assert!(
            (f64::from(source.output()) - bipolar).abs() < 1e-6,
            "{wave:?}"
        );
    }
}

#[test]
fn wave_switch_keeps_phase_and_output_valid() {
    let mut source = configured(
        SR,
        LfoWave::Sine,
        Polarity::Unipolar,
        Rate::Hz(6_000.0),
        0.0,
    );
    source.advance(Tick::free(3));
    for wave in WAVES {
        source.set_wave(wave);
        assert_valid(&source, "after set_wave");
        let out = source.advance(Tick::free(0));
        let expected = map(Polarity::Unipolar, eighth_table(wave)[3]);
        assert!((f64::from(out) - expected).abs() < 1e-6, "{wave:?}: {out}");
    }
}

#[test]
fn reset_restores_run_time_state_and_keeps_settings() {
    let mut source = LfoSource::new(SR);
    source.set_wave(LfoWave::SawDown);
    source.set_polarity(Polarity::Unipolar);
    source.set_rate(Rate::Hz(6_000.0));
    source.set_retrigger(false);
    source.advance(Tick::free(3));
    source.reset();
    assert_eq!(source.polarity(), Polarity::Unipolar);
    assert!((source.output() - 1.0).abs() < 1e-6, "{}", source.output());
    let out = source.advance(Tick::free(1));
    assert!((out - 0.875).abs() < 1e-6, "{out}");
    source.advance(Tick::free(1));
    let snapshot = source;
    source.gate_on(2.0);
    assert_eq!(source, snapshot);

    let mut beats = LfoSource::new(SR);
    beats.set_wave(LfoWave::SawUp);
    beats.set_rate(Rate::Beats(4.0));
    beats.gate_on(100.5);
    let out = beats.advance(Tick::new(0, 101.5));
    assert!((out - (2.0 * 0.25 - 1.0)).abs() < 1e-6);
    beats.reset();
    let out = beats.advance(Tick::new(0, 1.0));
    assert!((out - (2.0 * 0.25 - 1.0)).abs() < 1e-6, "{out}");
    let out = beats.advance(Tick::new(0, 101.5));
    assert!((out - (2.0 * 0.375 - 1.0)).abs() < 1e-6, "{out}");
    beats.gate_on(0.5);
    let out = beats.advance(Tick::new(0, 1.5));
    assert!(
        (out - (2.0 * 0.25 - 1.0)).abs() < 1e-6,
        "retrigger flag kept: {out}"
    );
}

#[test]
fn reset_state_equals_a_fresh_instance_with_the_same_settings() {
    let mut lcg = Lcg(31337);
    let junk_beats = [f64::NAN, 1.0e300, -7.5, 33.25, f64::INFINITY];
    let frame_choices = [0u32, 1, 99, u32::MAX];
    for rate in [
        Rate::Hz(3.3),
        Rate::Hz(0.0),
        Rate::Beats(1.5),
        Rate::Beats(-2.0),
    ] {
        for retrigger in [true, false] {
            for wave in WAVES {
                let apply = |source: &mut LfoSource| {
                    source.set_wave(wave);
                    source.set_polarity(Polarity::Unipolar);
                    source.set_rate(rate);
                    source.set_phase_offset(0.4);
                    source.set_retrigger(retrigger);
                };
                let mut dirty = LfoSource::new(SR);
                apply(&mut dirty);
                for _ in 0..50 {
                    dirty.advance(Tick::new(lcg.pick(&frame_choices), lcg.pick(&junk_beats)));
                    dirty.gate_on(lcg.pick(&junk_beats));
                }
                dirty.reset();
                let mut fresh = LfoSource::new(SR);
                apply(&mut fresh);
                fresh.reset();
                assert_eq!(dirty, fresh, "{wave:?} {rate:?} {retrigger}");
                assert_eq!(dirty.output().to_bits(), fresh.output().to_bits());
                dirty.reset();
                assert_eq!(dirty, fresh, "reset is idempotent");
                let mut a = dirty;
                let mut b = fresh;
                for frames in [1, 77, 4_096] {
                    let x = a.advance(Tick::new(frames, 3.5));
                    let y = b.advance(Tick::new(frames, 3.5));
                    assert_eq!(x.to_bits(), y.to_bits());
                }
            }
        }
    }
}

#[test]
fn reset_output_matches_closed_form_for_kept_settings() {
    for polarity in POLARITIES {
        for wave in WAVES {
            let mut source = configured(SR, wave, polarity, Rate::Hz(6_000.0), 0.0);
            source.advance(Tick::free(123));
            source.reset();
            let expected = map(polarity, eighth_table(wave)[0]);
            assert!(
                (f64::from(source.output()) - expected).abs() < 1e-6,
                "{wave:?} {polarity:?}"
            );
        }
    }
}

#[test]
fn extreme_ticks_and_gates_never_leave_the_polarity_range() {
    let beats = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1.0e300,
        -1.0e300,
        f64::MAX,
        f64::MIN,
        0.0,
        -0.0,
        1.0e15,
        -1.0e15,
        5e-324,
        0.1,
        -0.1,
    ];
    let rates = [
        Rate::Hz(1.0),
        Rate::Hz(1.0e30),
        Rate::Beats(0.001),
        Rate::Beats(1.0e30),
        Rate::Beats(f32::MIN_POSITIVE),
        Rate::Beats(f32::MAX),
        Rate::Beats(1.0),
        Rate::Beats(3.0),
    ];
    for wave in WAVES {
        for polarity in POLARITIES {
            for rate in rates {
                for offset in [0.0f32, 0.999_999_94, 0.5] {
                    let mut source = configured(SR, wave, polarity, rate, offset);
                    for &b in &beats {
                        for frames in [0, 1, u32::MAX] {
                            let out = source.advance(Tick::new(frames, b));
                            assert_eq!(out.to_bits(), source.output().to_bits());
                            assert_valid(&source, "extreme tick");
                        }
                        source.gate_on(b);
                        assert_valid(&source, "extreme gate");
                        let out = source.advance(Tick::new(u32::MAX, b));
                        assert_eq!(out.to_bits(), source.output().to_bits());
                        assert_valid(&source, "extreme tick after gate");
                    }
                }
            }
        }
    }
}

#[test]
fn random_operation_sequences_keep_output_finite_and_in_range() {
    let floats = [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.5,
        1.0e-30,
        1.0e30,
        -1.0e30,
        f32::MAX,
        f32::MIN,
        f32::MIN_POSITIVE,
        24_000.0,
        0.37,
    ];
    let beats = [f64::NAN, f64::INFINITY, -1.0e300, 0.0, 12.5, 1.0e15];
    let frames = [0u32, 1, 31, 32, 480, u32::MAX];
    let mut lcg = Lcg(2024);
    for sample_rate in [SR, 1.0, 192_000.0] {
        let mut source = LfoSource::new(sample_rate);
        for step in 0..20_000 {
            match lcg.next() % 9 {
                0 => source.set_wave(lcg.pick(&WAVES)),
                1 => source.set_polarity(lcg.pick(&POLARITIES)),
                2 => source.set_rate(Rate::Hz(lcg.pick(&floats))),
                3 => source.set_rate(Rate::Beats(lcg.pick(&floats))),
                4 => source.set_phase_offset(lcg.pick(&floats)),
                5 => source.set_retrigger(lcg.next() % 2 == 0),
                6 => source.gate_on(lcg.pick(&beats)),
                7 => {
                    source.advance(Tick::new(lcg.pick(&frames), lcg.pick(&beats)));
                }
                _ => {
                    if lcg.next() % 8 == 0 {
                        source.reset();
                    }
                }
            }
            assert_valid(&source, &format!("step {step}"));
        }
    }
}

#[test]
fn identical_operations_give_bit_identical_results() {
    let run = || {
        let mut source = LfoSource::new(SR);
        let mut bits = Vec::new();
        source.set_wave(LfoWave::Triangle);
        source.set_rate(Rate::Hz(5.5));
        source.set_phase_offset(0.3);
        for frames in [1, 480, 99_999, u32::MAX, 0, 32] {
            bits.push(source.advance(Tick::new(frames, 1.5)).to_bits());
        }
        source.set_rate(Rate::Beats(3.0));
        source.gate_on(7.25);
        for beats in [7.5, 9.0, 100.125] {
            bits.push(source.advance(Tick::new(5, beats)).to_bits());
        }
        (source, bits)
    };
    let (first, first_bits) = run();
    let (second, second_bits) = run();
    assert_eq!(first_bits, second_bits);
    assert_eq!(first, second);
}

#[test]
fn copies_are_independent_values() {
    let mut original = LfoSource::new(SR);
    original.set_rate(Rate::Hz(100.0));
    let mut copy = original;
    let cloned = Clone::clone(&original);
    assert_eq!(original, copy);
    assert_eq!(original, cloned);
    copy.advance(Tick::free(100));
    assert_ne!(original, copy);
    assert_eq!(original, cloned);
    assert_eq!(original.output(), 0.0);
}

#[test]
fn heap_counter_detects_allocation() {
    assert!(common::heap_events(|| drop(vec![1u8; 64])) > 0);
}

#[test]
fn setters_gates_and_long_runs_never_touch_the_heap() {
    let mut source = LfoSource::new(SR);
    let floats = [f32::NAN, f32::INFINITY, -1.0, 0.0, 0.3, 7.0, 1.0e30];
    let events = common::heap_events(|| {
        for wave in WAVES {
            source.set_wave(wave);
            for polarity in POLARITIES {
                source.set_polarity(polarity);
                for value in floats {
                    source.set_rate(Rate::Hz(value));
                    source.set_rate(Rate::Beats(value));
                    source.set_phase_offset(value);
                    source.set_retrigger(value > 0.0);
                    source.gate_on(f64::from(value));
                    source.advance(Tick::new(u32::MAX, f64::from(value)));
                }
            }
        }
        source.set_retrigger(true);
        source.set_rate(Rate::Hz(7.3));
        for i in 0..200_000u32 {
            source.advance(Tick::new(i % 513, f64::from(i) * 0.01));
            if i % 1_000 == 0 {
                source.gate_on(f64::from(i));
                source.advance(Tick::free(u32::MAX));
            }
        }
        source.set_rate(Rate::Beats(2.0));
        for i in 0..200_000u32 {
            source.advance(Tick::new(32, f64::from(i) * 0.05));
        }
        source.reset();
        let copy = source;
        assert_eq!(copy, source);
    });
    assert_eq!(events, 0);
}

#[test]
fn the_last_phase_before_the_wrap_stays_below_one_turn() {
    let sample_rate = 4_294_967_296.0f32;
    for wave in [LfoWave::SawUp, LfoWave::SawDown] {
        let mut source = LfoSource::new(sample_rate);
        source.set_wave(wave);
        source.set_rate(Rate::Hz(1.0));
        let out = source.advance(Tick::free(u32::MAX));
        match wave {
            LfoWave::SawUp => assert!(out < 1.0 && out > 0.999_999, "{out}"),
            _ => assert!(out > -1.0 && out < -0.999_999, "{out}"),
        }
        let out = source.advance(Tick::free(1));
        let expected = if wave == LfoWave::SawUp { -1.0 } else { 1.0 };
        assert_eq!(out, expected);
    }
}
