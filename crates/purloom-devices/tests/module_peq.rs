use std::f64::consts::{PI, TAU};

use purloom_devices::{ModuleEntry, ModuleRegistry, StereoEffect};

const RATES: [u32; 5] = [8_000, 44_100, 48_000, 96_000, 192_000];
const SILENCE: f64 = 1e-6;

fn peq_entry() -> ModuleEntry {
    ModuleRegistry::builtin()
        .get("purloom.peq", 1)
        .unwrap()
        .clone()
}

fn peq(frequency: f32, q: f32, gain_db: f32, rate: u32) -> Box<dyn StereoEffect> {
    (peq_entry().build)(&[frequency, q, gain_db], rate)
}

fn cookbook(frequency: f64, q: f64, gain_db: f64, rate: f64) -> ([f64; 3], [f64; 2], f64, f64) {
    let frequency = frequency.clamp(10f64.min(0.49 * rate), 0.49 * rate);
    let amplitude = 10f64.powf(gain_db / 40.0);
    let (sin, cos) = (TAU * frequency / rate).sin_cos();
    let alpha = sin / (2.0 * q);
    let a0 = 1.0 + alpha / amplitude;
    (
        [
            (1.0 + alpha * amplitude) / a0,
            -2.0 * cos / a0,
            (1.0 - alpha * amplitude) / a0,
        ],
        [-2.0 * cos / a0, (1.0 - alpha / amplitude) / a0],
        amplitude,
        alpha,
    )
}

fn pole_decay_per_frame(denominator: [f64; 2]) -> f64 {
    let [a1, a2] = denominator;
    let discriminant = a1 * a1 - 4.0 * a2;
    let radius = if discriminant < 0.0 {
        a2.sqrt()
    } else {
        let root = discriminant.sqrt();
        ((-a1 + root) / 2.0).abs().max(((-a1 - root) / 2.0).abs())
    };
    -radius.ln()
}

fn impulse_response(coefficients: ([f64; 3], [f64; 2], f64, f64), frames: usize) -> Vec<f64> {
    let (b, a, _, _) = coefficients;
    let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
    (0..frames)
        .map(|n| {
            let x = if n == 0 { 1.0 } else { 0.0 };
            let y = b[0] * x + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
            (x2, x1, y2, y1) = (x1, x, y1, y);
            y
        })
        .collect()
}

fn rbj_response_db(probe: f64, centre: f64, q: f64, gain_db: f64, rate: f64) -> f64 {
    let amplitude = 10f64.powf(gain_db / 40.0);
    let ratio = (PI * probe / rate).tan() / (PI * centre / rate).tan();
    let detuning = 1.0 - ratio * ratio;
    let numerator = detuning * detuning + (ratio * amplitude / q).powi(2);
    let denominator = detuning * detuning + (ratio / (amplitude * q)).powi(2);
    10.0 * (numerator / denominator).log10()
}

fn fitted_amplitude(samples: &[f32], first_index: usize, omega: f64) -> f64 {
    let (mut cc, mut ss, mut cs, mut yc, mut ys) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (offset, sample) in samples.iter().enumerate() {
        let (sin, cos) = (omega * (first_index + offset) as f64).sin_cos();
        let y = f64::from(*sample);
        cc += cos * cos;
        ss += sin * sin;
        cs += cos * sin;
        yc += y * cos;
        ys += y * sin;
    }
    let determinant = cc * ss - cs * cs;
    let cosine = (yc * ss - ys * cs) / determinant;
    let sine = (ys * cc - yc * cs) / determinant;
    cosine.hypot(sine)
}

fn measured_response_db(
    effect: &mut dyn StereoEffect,
    probe: f64,
    rate: f64,
    settle: usize,
) -> (f64, f64) {
    let omega = TAU * probe / rate;
    let window = 4096.max((40.0 * rate / probe) as usize);
    let total = settle + window;
    let mut left: Vec<f32> = (0..total)
        .map(|n| (omega * n as f64).sin() as f32)
        .collect();
    let mut right: Vec<f32> = (0..total)
        .map(|n| (0.5 * (omega * n as f64).cos()) as f32)
        .collect();
    for (left, right) in left.chunks_mut(480).zip(right.chunks_mut(480)) {
        effect.process(left, right);
    }
    let left_db = 20.0 * fitted_amplitude(&left[settle..], settle, omega).log10();
    let right_db = 20.0 * (fitted_amplitude(&right[settle..], settle, omega) / 0.5).log10();
    (left_db, right_db)
}

#[test]
fn steady_state_amplitude_matches_the_rbj_closed_form_at_every_rate() {
    let settings: [(f32, f32, f32); 8] = [
        (1_000.0, 0.707, 12.0),
        (1_000.0, 0.707, -12.0),
        (250.0, 4.0, 18.0),
        (4_000.0, 1.5, -9.0),
        (100.0, 3.0, 6.0),
        (1_000.0, 0.707, 0.0),
        (2_000.0, 0.3, 24.0),
        (60.0, 1.0, -24.0),
    ];
    let mut measurements = 0;
    for rate in RATES {
        let rate_f = f64::from(rate);
        for (frequency, q, gain_db) in settings
            .into_iter()
            .filter(|setting| f64::from(setting.0) < 0.4 * rate_f)
        {
            let (_, a, _, _) = cookbook(
                f64::from(frequency),
                f64::from(q),
                f64::from(gain_db),
                rate_f,
            );
            let settle = (14.0 / pole_decay_per_frame(a)).ceil() as usize + 64;
            let centre = f64::from(frequency);
            let mut probes: Vec<f64> = [2.0, 4.0, 8.0, 16.0, 32.0]
                .iter()
                .map(|divisor| rate_f * divisor / 96.0)
                .collect();
            probes.extend([centre, centre / 2.0, centre * 2.0]);
            for probe in probes.into_iter().filter(|probe| *probe < 0.4 * rate_f) {
                let expected =
                    rbj_response_db(probe, centre, f64::from(q), f64::from(gain_db), rate_f);
                let mut effect = peq(frequency, q, gain_db, rate);
                let (left, right) = measured_response_db(effect.as_mut(), probe, rate_f, settle);
                let label =
                    format!("{rate} Hz, {frequency} Hz Q {q} {gain_db} dB, probe {probe:.2} Hz");
                assert!(
                    (left - expected).abs() < 0.01,
                    "left {label}: {left} against {expected}"
                );
                assert!(
                    (right - expected).abs() < 0.01,
                    "right {label}: {right} against {expected}"
                );
                measurements += 1;
            }
        }
    }
    assert!(measurements > 150, "{measurements}");
}

#[test]
fn the_centre_frequency_reaches_the_requested_gain() {
    for rate in RATES {
        for gain_db in [-24.0f32, -6.0, 6.0, 24.0] {
            let rate_f = f64::from(rate);
            let (_, a, _, _) = cookbook(1_000.0, 2.0, f64::from(gain_db), rate_f);
            let settle = (14.0 / pole_decay_per_frame(a)).ceil() as usize + 64;
            let mut effect = peq(1_000.0, 2.0, gain_db, rate);
            let (left, right) = measured_response_db(effect.as_mut(), 1_000.0, rate_f, settle);
            assert!(
                (left - f64::from(gain_db)).abs() < 0.01,
                "{rate} Hz {gain_db} dB: {left}"
            );
            assert!(
                (right - f64::from(gain_db)).abs() < 0.01,
                "{rate} Hz {gain_db} dB: {right}"
            );
        }
    }
}

#[test]
fn parameters_reach_the_filter_through_the_registry_mapping() {
    let entry = peq_entry();
    let rate = 48_000u32;
    for (frequency, q, gain) in [(0.5f64, 0.5f64, 0.75f64), (0.6, 0.4, 0.2), (0.3, 0.8, 0.9)] {
        let actual = entry.actual_values([("freq", frequency), ("q", q), ("gain_db", gain)]);
        let narrowed = |value: f64| f64::from(value as f32);
        let expected_frequency = 20.0 * 1000f64.powf(narrowed(frequency));
        let expected_q = 0.1 * 400f64.powf(narrowed(q));
        let expected_gain = -24.0 + 48.0 * narrowed(gain);
        assert!((f64::from(actual.values[0]) / expected_frequency - 1.0).abs() < 2e-7);
        assert!((f64::from(actual.values[1]) / expected_q - 1.0).abs() < 2e-7);
        assert!((f64::from(actual.values[2]) - expected_gain).abs() < 2e-6);
        let rate_f = f64::from(rate);
        let (_, a, _, _) = cookbook(
            f64::from(actual.values[0]),
            f64::from(actual.values[1]),
            f64::from(actual.values[2]),
            rate_f,
        );
        let settle = (14.0 / pole_decay_per_frame(a)).ceil() as usize + 64;
        let mut effect = (entry.build)(&actual.values, rate);
        let probe = f64::from(actual.values[0]);
        let (left, right) = measured_response_db(effect.as_mut(), probe, rate_f, settle);
        let expected = rbj_response_db(
            probe,
            probe,
            f64::from(actual.values[1]),
            f64::from(actual.values[2]),
            rate_f,
        );
        assert!((left - expected).abs() < 0.01 && (right - expected).abs() < 0.01);
        assert!((expected - f64::from(actual.values[2])).abs() < 1e-9);
    }
}

fn closed_form_tail(frequency: f64, q: f64, gain_db: f64, rate: f64) -> f64 {
    let (_, _, amplitude, alpha) = cookbook(frequency, q, gain_db, rate);
    13.8155 * amplitude / alpha
}

#[test]
fn the_tail_is_zero_at_zero_db_and_positive_otherwise() {
    for rate in RATES {
        for (frequency, q) in [(20.0f32, 0.1f32), (1_000.0, 0.707), (20_000.0, 40.0)] {
            assert_eq!(peq(frequency, q, 0.0, rate).tail_frames(), 0);
            assert_eq!(peq(frequency, q, -0.0, rate).tail_frames(), 0);
            for gain_db in [-24.0f32, -1.0, -0.01, 0.01, 1.0, 24.0] {
                assert!(
                    peq(frequency, q, gain_db, rate).tail_frames() > 0,
                    "{rate} Hz {frequency} Hz Q {q} {gain_db} dB"
                );
            }
        }
    }
    let entry = peq_entry();
    let defaults = entry.actual_values(std::iter::empty());
    assert_eq!((entry.build)(&defaults.values, 48_000).tail_frames(), 0);
}

#[test]
fn the_tail_follows_the_closed_form_where_that_is_sufficient() {
    for (frequency, q, gain_db, rate, expected) in [
        (1_000.0f32, 0.707f32, 6.0f32, 48_000u32, 212u64),
        (1_000.0, 0.707, 12.0, 48_000, 299),
        (1_000.0, 0.707, 24.0, 48_000, 596),
        (100.0, 4.0, 12.0, 44_100, 15_479),
    ] {
        let tail = peq(frequency, q, gain_db, rate).tail_frames();
        let formula = closed_form_tail(
            f64::from(frequency),
            f64::from(q),
            f64::from(gain_db),
            f64::from(rate),
        )
        .ceil() as u64;
        assert_eq!(formula, expected, "the test formula");
        assert_eq!(
            tail, expected,
            "{frequency} Hz Q {q} {gain_db} dB at {rate} Hz"
        );
    }
}

#[test]
fn the_tail_is_never_shorter_than_the_closed_form_and_never_longer_than_ten_seconds() {
    let entry = peq_entry();
    for rate in RATES {
        for frequency in [20.0f32, 63.0, 250.0, 1_000.0, 4_000.0, 12_000.0, 20_000.0] {
            for q in [0.1f32, 0.3, 0.707, 2.0, 8.0, 40.0] {
                for gain_db in [-24.0f32, -12.0, -3.0, -0.5, 0.5, 3.0, 12.0, 24.0] {
                    let tail = (entry.build)(&[frequency, q, gain_db], rate).tail_frames();
                    let cap = 10 * u64::from(rate);
                    let formula = closed_form_tail(
                        f64::from(frequency),
                        f64::from(q),
                        f64::from(gain_db),
                        f64::from(rate),
                    )
                    .ceil() as u64;
                    assert!(
                        tail <= cap,
                        "{rate} Hz {frequency} Hz Q {q} {gain_db} dB: {tail}"
                    );
                    assert!(
                        tail >= formula.min(cap),
                        "{rate} Hz {frequency} Hz Q {q} {gain_db} dB: {tail} below {formula}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_tail_is_capped_at_ten_seconds_of_frames() {
    for rate in [8_000u32, 44_100, 48_000, 96_000, 192_000] {
        let tail = peq(20.0, 40.0, 24.0, rate).tail_frames();
        assert_eq!(tail, 10 * u64::from(rate), "{rate} Hz");
        let formula = closed_form_tail(20.0, 40.0, 24.0, f64::from(rate));
        assert!(formula > 10.0 * f64::from(rate), "{rate} Hz: {formula}");
    }
    let cut = peq(20.0, 40.0, -24.0, 48_000).tail_frames();
    assert_eq!(
        cut,
        closed_form_tail(20.0, 40.0, -24.0, 48_000.0).ceil() as u64
    );
    assert!(cut < 480_000);
}

fn assert_silent_after_the_tail(frequency: f32, q: f32, gain_db: f32, rate: u32) {
    let label = format!("{rate} Hz, {frequency} Hz Q {q} {gain_db} dB");
    let mut effect = peq(frequency, q, gain_db, rate);
    let tail = effect.tail_frames() as usize;
    let window = tail + 3_000;
    let coefficients = cookbook(
        f64::from(frequency),
        f64::from(q),
        f64::from(gain_db),
        f64::from(rate),
    );
    let reference = impulse_response(coefficients, 2 * tail + 3_000);
    let last_loud = reference
        .iter()
        .rposition(|sample| sample.abs() >= SILENCE)
        .map_or(0, |index| index + 1);
    assert!(
        last_loud <= tail,
        "{label}: the reference response is still above -120 dB at frame {last_loud}, tail {tail}"
    );
    let closed_form = closed_form_tail(
        f64::from(frequency),
        f64::from(q),
        f64::from(gain_db),
        f64::from(rate),
    )
    .ceil() as usize;
    assert!(
        tail == closed_form || tail <= 3 * last_loud + 64,
        "{label}: tail {tail} against the response ending at {last_loud}"
    );

    let mut left = vec![0.0f32; window];
    let mut right = vec![0.0f32; window];
    left[0] = 1.0;
    right[0] = -1.0;
    effect.process(&mut left, &mut right);
    for n in 0..64.min(window) {
        assert!(
            (f64::from(left[n]) - reference[n]).abs() < 1e-6,
            "{label}: frame {n} is {} against {}",
            left[n],
            reference[n]
        );
        assert_eq!(left[n], -right[n], "{label}: frame {n}");
    }
    for n in tail..window {
        assert!(
            f64::from(left[n]).abs() < SILENCE && f64::from(right[n]).abs() < SILENCE,
            "{label}: frame {n} is {} / {}",
            left[n],
            right[n]
        );
    }
}

#[test]
fn the_impulse_response_is_below_minus_120_db_after_the_tail() {
    let entry = peq_entry();
    let mut checked = 0;
    let mut skipped_long = 0;
    for rate in RATES {
        for frequency in [20.0f32, 100.0, 1_000.0, 5_000.0, 20_000.0] {
            for q in [0.1f32, 0.5, 0.707, 2.0, 10.0, 40.0] {
                for gain_db in [-24.0f32, -12.0, -6.0, -1.0, 1.0, 6.0, 12.0, 24.0] {
                    let tail = (entry.build)(&[frequency, q, gain_db], rate).tail_frames();
                    if tail > 60_000 {
                        skipped_long += 1;
                        continue;
                    }
                    assert_silent_after_the_tail(frequency, q, gain_db, rate);
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 900, "{checked} checked, {skipped_long} skipped");
}

#[test]
fn near_the_double_pole_the_tail_stays_close_to_the_true_ringing_time() {
    for (q, boost) in [
        (0.25f32, 2.0f64),
        (0.4, 1.25),
        (0.2, 2.5),
        (0.3, 5.0 / 3.0),
        (0.15, 10.0 / 3.0),
    ] {
        for offset in [-0.05f64, -0.01, 0.0, 0.01, 0.05] {
            let gain_db = (40.0 * boost.log10() + offset) as f32;
            for rate in [44_100u32, 48_000, 96_000] {
                for frequency in [200.0f32, 1_000.0, 5_000.0] {
                    let label = format!("{rate} Hz, {frequency} Hz Q {q} {gain_db} dB");
                    let tail = peq(frequency, q, gain_db, rate).tail_frames() as usize;
                    let reference = impulse_response(
                        cookbook(
                            f64::from(frequency),
                            f64::from(q),
                            f64::from(gain_db),
                            f64::from(rate),
                        ),
                        2 * tail + 3_000,
                    );
                    let last_loud = reference
                        .iter()
                        .rposition(|sample| sample.abs() >= SILENCE)
                        .map_or(0, |index| index + 1);
                    let closed_form = closed_form_tail(
                        f64::from(frequency),
                        f64::from(q),
                        f64::from(gain_db),
                        f64::from(rate),
                    )
                    .ceil() as usize;
                    assert!(last_loud <= tail, "{label}: {last_loud} against {tail}");
                    assert!(
                        tail == closed_form || tail as f64 <= 1.2 * last_loud as f64 + 8.0,
                        "{label}: tail {tail} against the response ending at {last_loud}"
                    );
                }
            }
        }
    }
}

#[test]
fn at_a_quarter_of_the_sample_rate_the_real_poles_mirror_each_other_and_the_tail_is_tight() {
    for rate in [8_000u32, 44_100, 48_000] {
        let frequency = rate as f32 / 4.0;
        for q in [0.1f32, 0.2, 0.3, 0.5] {
            for gain_db in [-24.0f32, -18.0, -12.0, -6.0, 6.0] {
                let label = format!("{rate} Hz, {frequency} Hz Q {q} {gain_db} dB");
                let tail = peq(frequency, q, gain_db, rate).tail_frames() as usize;
                let reference = impulse_response(
                    cookbook(
                        f64::from(frequency),
                        f64::from(q),
                        f64::from(gain_db),
                        f64::from(rate),
                    ),
                    2 * tail + 3_000,
                );
                let last_loud = reference
                    .iter()
                    .rposition(|sample| sample.abs() >= SILENCE)
                    .map_or(0, |index| index + 1);
                let closed_form = closed_form_tail(
                    f64::from(frequency),
                    f64::from(q),
                    f64::from(gain_db),
                    f64::from(rate),
                )
                .ceil() as usize;
                assert!(last_loud <= tail, "{label}: {last_loud} against {tail}");
                assert!(
                    tail == closed_form || tail as f64 <= 1.05 * last_loud as f64 + 2.0,
                    "{label}: tail {tail} against the response ending at {last_loud}"
                );
            }
        }
    }
}

#[test]
fn a_centre_frequency_above_the_nyquist_guard_is_clamped_in_the_tail_like_in_the_filter() {
    for rate in [8_000u32, 22_050, 32_000, 44_100] {
        for q in [0.5f32, 2.0, 8.0] {
            for gain_db in [-12.0f32, 12.0] {
                assert_silent_after_the_tail(20_000.0, q, gain_db, rate);
            }
        }
    }
}

#[test]
fn the_tail_covers_cuts_and_wide_filters_where_the_closed_form_alone_falls_short() {
    for (frequency, q, gain_db, rate, closed_form) in [
        (1_000.0f32, 0.707f32, -12.0f32, 48_000u32, 76u64),
        (1_000.0, 0.707, -24.0, 48_000, 38),
        (1_000.0, 0.1, -24.0, 48_000, 6),
        (1_000.0, 0.1, 24.0, 48_000, 85),
        (2_000.0, 0.2, 24.0, 22_050, 41),
    ] {
        let tail = peq(frequency, q, gain_db, rate).tail_frames();
        let formula = closed_form_tail(
            f64::from(frequency),
            f64::from(q),
            f64::from(gain_db),
            f64::from(rate),
        )
        .ceil() as u64;
        assert_eq!(formula, closed_form, "the test formula");
        assert!(
            tail > closed_form,
            "{frequency} Hz Q {q} {gain_db} dB at {rate} Hz: {tail}"
        );
        assert_silent_after_the_tail(frequency, q, gain_db, rate);
    }
    assert!(peq(1_000.0, 0.707, -12.0, 48_000).tail_frames() >= 202);
    assert!(peq(1_000.0, 0.1, -24.0, 48_000).tail_frames() >= 2_440);
}

#[test]
fn the_channels_are_independent_and_never_swapped() {
    for rate in [44_100u32, 96_000] {
        let frames = 3_000;
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut noise = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 40) as f32 / (1u64 << 23) as f32) - 1.0
        };
        let a: Vec<f32> = (0..frames).map(|_| noise()).collect();
        let b: Vec<f32> = (0..frames).map(|_| noise() * 0.25).collect();
        let (mut both_left, mut both_right) = (a.clone(), b.clone());
        peq(900.0, 1.3, 11.0, rate).process(&mut both_left, &mut both_right);
        let (mut only_left, mut silent) = (a.clone(), vec![0.0; frames]);
        peq(900.0, 1.3, 11.0, rate).process(&mut only_left, &mut silent);
        let (mut silent, mut only_right) = (vec![0.0; frames], b.clone());
        peq(900.0, 1.3, 11.0, rate).process(&mut silent, &mut only_right);
        assert_ne!(both_left, a);
        assert_ne!(both_right, b);
        assert_eq!(
            both_left
                .iter()
                .copied()
                .map(f32::to_bits)
                .collect::<Vec<_>>(),
            only_left
                .iter()
                .copied()
                .map(f32::to_bits)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            both_right
                .iter()
                .copied()
                .map(f32::to_bits)
                .collect::<Vec<_>>(),
            only_right
                .iter()
                .copied()
                .map(f32::to_bits)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn zero_db_leaves_the_signal_unchanged_to_within_rounding() {
    for rate in RATES {
        for (frequency, q) in [(1_000.0f32, 0.707f32), (30.0, 12.0), (15_000.0, 0.2)] {
            let mut state = 0xDEAD_BEEF_1234_5678u64;
            let mut left: Vec<f32> = (0..2_000)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    ((state >> 40) as f32 / (1u64 << 23) as f32) - 1.0
                })
                .collect();
            let original = left.clone();
            let mut right = left.clone();
            peq(frequency, q, 0.0, rate).process(&mut left, &mut right);
            for (before, after) in original.iter().zip(&left) {
                assert!(
                    (before - after).abs() < 1e-6,
                    "{rate} Hz {frequency} Hz: {before} {after}"
                );
            }
        }
    }
}

fn render(values: &[f32], rate: u32) -> (Vec<u32>, u64) {
    let mut effect = (peq_entry().build)(values, rate);
    let mut left: Vec<f32> = (0..1_500)
        .map(|n| ((n * 37 % 101) as f32 - 50.0) / 60.0)
        .collect();
    let mut right: Vec<f32> = (0..1_500)
        .map(|n| ((n * 53 % 89) as f32 - 44.0) / 50.0)
        .collect();
    effect.process(&mut left, &mut right);
    (
        left.iter()
            .chain(&right)
            .map(|sample| sample.to_bits())
            .collect(),
        effect.tail_frames(),
    )
}

#[test]
fn unusable_values_fall_back_to_the_defaults_and_out_of_range_values_clamp() {
    let defaults = [1_000.0f32, 0.707, 0.0];
    for rate in [48_000u32, 8_000] {
        assert_eq!(render(&[], rate), render(&defaults, rate));
        assert_eq!(
            render(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY], rate),
            render(&defaults, rate)
        );
        assert_eq!(render(&[500.0], rate), render(&[500.0, 0.707, 0.0], rate));
        assert_eq!(
            render(&[500.0, 3.0], rate),
            render(&[500.0, 3.0, 0.0], rate)
        );
        assert_eq!(
            render(&[1e9, 1e9, 1e9], rate),
            render(&[20_000.0, 40.0, 24.0], rate)
        );
        assert_eq!(
            render(&[-1e9, -1e9, -1e9], rate),
            render(&[20.0, 0.1, -24.0], rate)
        );
        assert_eq!(
            render(&[1.0, 0.0, 5.0, 9.0, 9.0], rate),
            render(&[20.0, 0.1, 5.0], rate)
        );
    }
}

#[test]
fn an_unusable_sample_rate_counts_as_48_khz_like_the_dsp_kernels() {
    let values = [800.0f32, 1.1, 9.0];
    assert_eq!(render(&values, 0), render(&values, 48_000));
    assert_eq!(
        peq(5_000.0, 40.0, 24.0, 0).tail_frames(),
        peq(5_000.0, 40.0, 24.0, 48_000).tail_frames()
    );
}

#[test]
fn every_corner_stays_finite_and_rings_out_at_every_rate() {
    let mut state = 0x0123_4567_89AB_CDEFu64;
    for rate in RATES {
        for frequency in [20.0f32, 1_000.0, 20_000.0] {
            for q in [0.1f32, 0.707, 40.0] {
                for gain_db in [-24.0f32, 24.0] {
                    let mut effect = peq(frequency, q, gain_db, rate);
                    let tail = effect.tail_frames() as usize;
                    let silent_frames = tail.min(20_000);
                    let mut left: Vec<f32> = (0..400)
                        .map(|_| {
                            state ^= state << 13;
                            state ^= state >> 7;
                            state ^= state << 17;
                            ((state >> 40) as f32 / (1u64 << 23) as f32) - 1.0
                        })
                        .collect();
                    left.extend(std::iter::repeat(0.0).take(silent_frames));
                    let mut right = left.clone();
                    effect.process(&mut left, &mut right);
                    assert!(
                        left.iter()
                            .chain(&right)
                            .all(|sample| sample.is_finite() && sample.abs() < 100.0),
                        "{rate} Hz {frequency} Hz Q {q} {gain_db} dB"
                    );
                }
            }
        }
    }
}
