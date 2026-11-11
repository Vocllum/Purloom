use purloom_dsp::sample_rate::validated;
use purloom_dsp::{Lfo, LfoShape};

const RATE: f32 = 48_000.0;
const SHAPES: [LfoShape; 7] = [
    LfoShape::Sine,
    LfoShape::Triangle,
    LfoShape::SawUp,
    LfoShape::SawDown,
    LfoShape::Square,
    LfoShape::SampleHold,
    LfoShape::SmoothRandom,
];
const INVALID_RATES: [f32; 8] = [
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    0.0,
    -0.0,
    -1.0,
    -RATE,
    f32::MIN,
];

#[test]
fn invalid_sample_rates_become_48_khz_and_positive_finite_rates_are_preserved() {
    for invalid in INVALID_RATES {
        assert_eq!(validated(invalid), 48_000.0, "{invalid}");
    }
    for valid in [
        f32::from_bits(1),
        f32::MIN_POSITIVE,
        0.5,
        1.0,
        32.0,
        44_100.0,
        48_000.0,
        192_000.0,
        f32::MAX,
    ] {
        assert_eq!(validated(valid), valid);
    }
}

#[test]
fn lfo_stops_for_invalid_frequencies_at_every_sample_rate() {
    for hz in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -1.0, -0.0, 0.0] {
        for sample_rate in [RATE, f32::NAN, 0.0, -RATE] {
            let mut lfo = Lfo::new(3);
            lfo.set_rate(hz, sample_rate);
            lfo.retrigger(0.25);
            let before = lfo;
            assert_eq!(
                lfo.advance(10_000, LfoShape::Sine),
                before.value(LfoShape::Sine)
            );
            assert_eq!(lfo, before, "{hz} Hz at {sample_rate}");
        }
    }
}

#[test]
fn lfo_runs_as_if_at_48_khz_for_every_invalid_sample_rate() {
    for sample_rate in INVALID_RATES {
        for hz in [0.37, 7.5, 1_000.0, 30_000.0] {
            let mut lfo = Lfo::new(5);
            lfo.set_rate(hz, sample_rate);
            let mut explicit = Lfo::new(5);
            explicit.set_rate(hz, 48_000.0);
            assert_eq!(lfo, explicit, "{hz} Hz at {sample_rate}");
            for shape in SHAPES {
                for frames in [1, 32, 100_000] {
                    assert_eq!(lfo.advance(frames, shape), explicit.advance(frames, shape));
                }
            }
            assert_eq!(lfo, explicit);
            assert!(lfo.phase() != 0.0 || hz == 0.0);
        }
    }
}

#[test]
fn lfo_keeps_tiny_positive_sample_rates_instead_of_replacing_them() {
    let mut quarter = Lfo::new(1);
    quarter.set_rate(1.0, 4.0);
    quarter.advance(2, LfoShape::Sine);
    assert_eq!(quarter.phase(), 0.5);
    let mut tiny = Lfo::new(1);
    tiny.set_rate(1.0, f32::MIN_POSITIVE);
    let mut nyquist = Lfo::new(1);
    nyquist.set_rate(RATE / 2.0, RATE);
    assert_eq!(tiny, nyquist);
}

#[test]
fn lfo_rates_above_nyquist_still_run_at_half_the_sample_rate() {
    let mut fast = Lfo::new(1);
    fast.set_rate(100_000.0, RATE);
    let mut nyquist = Lfo::new(1);
    nyquist.set_rate(RATE / 2.0, RATE);
    assert_eq!(fast, nyquist);
    nyquist.advance(1, LfoShape::Sine);
    assert_eq!(nyquist.phase(), 0.5);
}
