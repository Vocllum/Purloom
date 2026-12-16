mod common;
mod modsupport;

use std::f64::consts::TAU;

use modsupport::{build, call, control_in, def, flat, period, silent, Case, RATES};
use purloom_devices::modulator::Tick;
use purloom_devices::{Frame, Rig, Slope};

const SINE: f32 = 0.0;
const SAW: f32 = 1.0;
const SQUARE: f32 = 2.0;
const TRIANGLE: f32 = 3.0;

fn render(rate: u32, wave: f32, pitch: Slope, tune: Slope, periods: usize) -> Vec<f32> {
    let mut module = build(&def("purloom.osc"), rate, &[wave, tune.to]);
    let ins = [control_in(pitch), silent()];
    let mut frames = |k: usize| {
        call(
            module.as_mut(),
            period(32 * k as i64),
            &ins,
            &[flat(wave), tune],
        )
    };
    (0..periods)
        .flat_map(|k| frames(k).audio.swap_remove(1))
        .collect()
}

fn frequency(semitones: f64) -> f64 {
    440.0 * 2f64.powf((semitones - 69.0) / 12.0)
}

#[test]
fn the_sine_matches_an_f64_oracle_to_1e_6_at_every_rate() {
    for rate in RATES {
        for (pitch, tune) in [(57.0f32, 0.0f32), (60.0, 0.5), (127.0, -24.0), (0.0, 24.0)] {
            let got = render(rate, SINE, flat(pitch), flat(tune), 3 * rate as usize / 32);
            let step = frequency(f64::from(pitch) + f64::from(tune)) / f64::from(rate);
            for (n, sample) in got.iter().enumerate() {
                let want = (TAU * (n as f64 * step).fract()).sin();
                assert!(
                    (f64::from(*sample) - want).abs() <= 1e-6,
                    "{rate} {pitch} {tune} {n}"
                );
            }
        }
    }
}

#[test]
fn saw_square_and_triangle_have_the_analytic_period_symmetry_and_zero_mean() {
    let wave = |wave| render(44_000, wave, flat(45.0), flat(0.0), 400 * 10 / 32);
    for kind in [SINE, SAW, SQUARE, TRIANGLE] {
        let out = wave(kind);
        let mean = out[..4000].iter().map(|x| f64::from(*x)).sum::<f64>() / 4000.0;
        assert!(mean.abs() <= 1e-3, "{kind} mean {mean}");
        assert!(
            (0..3000).all(|n| (out[n + 400] - out[n]).abs() <= 1e-5),
            "{kind} period"
        );
    }
    let (saw, square, triangle) = (wave(SAW), wave(SQUARE), wave(TRIANGLE));
    for n in 2..398 {
        assert!(
            (f64::from(saw[n]) - (2.0 * n as f64 / 400.0 - 1.0)).abs() <= 1e-6,
            "saw {n}"
        );
        assert!(
            (saw[400 - n] + saw[n]).abs() <= 1e-6,
            "saw odd symmetry {n}"
        );
    }
    for n in 0..200 {
        assert!(
            (square[n + 200] + square[n]).abs() <= 1e-6,
            "square half period {n}"
        );
        assert!(
            (triangle[n + 200] + triangle[n]).abs() <= 1e-6,
            "triangle half period {n}"
        );
    }
    assert_eq!(
        (square[100], square[300], triangle[100], triangle[300]),
        (1.0, -1.0, 1.0, -1.0)
    );
    assert!((0..100).all(|n| (f64::from(triangle[n + 1] - triangle[n]) - 0.01).abs() <= 1e-6));
}

fn alias_ratio(samples: &[f32], rate: f64, f: f64) -> f64 {
    let total: f64 = samples.iter().map(|x| f64::from(*x).powi(2)).sum();
    let line = |h: usize| {
        let w = TAU * f * h as f64 / rate;
        let project = |(re, im): (f64, f64), (i, x): (usize, &f32)| {
            let (sin, cos) = (w * i as f64).sin_cos();
            (re + f64::from(*x) * cos, im + f64::from(*x) * sin)
        };
        let (re, im) = samples.iter().enumerate().fold((0.0, 0.0), project);
        2.0 * (re * re + im * im) / samples.len() as f64
    };
    let lines: Vec<f64> = (1..=(rate / 2.0 / f) as usize).map(line).collect();
    (total - lines.iter().sum::<f64>()).max(0.0) / lines[0]
}

#[test]
fn polyblep_keeps_aliasing_far_below_the_naive_saw_and_square() {
    let (rate, f) = (48_000u32, 3520.0);
    for wave in [SAW, SQUARE] {
        let phase = |n: usize| (n as f64 * f / f64::from(rate)).fract();
        let naive = |n| match wave == SAW {
            true => 2.0 * phase(n) - 1.0,
            false => {
                if phase(n) < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
        };
        let out = render(rate, wave, flat(105.0), flat(0.0), 1500);
        let reference: Vec<f32> = (0..out.len()).map(|n| naive(n) as f32).collect();
        let (got, bare) = (
            alias_ratio(&out, 48_000.0, f),
            alias_ratio(&reference, 48_000.0, f),
        );
        assert!(bare > 0.02, "the naive wave aliases: {bare}");
        assert!(
            got < bare / 10.0 && got < 0.01,
            "wave {wave}: {got} against naive {bare}"
        );
    }
}

#[test]
fn a_pitch_ramp_follows_the_per_sample_frequency_and_every_cut_gives_the_same_bits() {
    let slope = Slope {
        from: 60.0,
        to: 72.0,
    };
    let mut phase: f64 = 0.0;
    for (i, sample) in render(48_000, SINE, slope, flat(0.0), 1).iter().enumerate() {
        assert!(
            (f64::from(*sample) - (TAU * phase).sin()).abs() <= 1e-6,
            "ramp {i}"
        );
        phase += frequency(60.0 + 12.0 * (i + 1) as f64 / 32.0) / 48_000.0;
    }
    let params = [flat(SAW), flat(0.0)];
    let ins = [control_in(slope), silent()];
    let mut whole = build(&def("purloom.osc"), 48_000, &[SAW, 0.0]);
    let whole = call(whole.as_mut(), period(0), &ins, &params)
        .audio
        .swap_remove(1);
    let mut module = build(&def("purloom.osc"), 48_000, &[SAW, 0.0]);
    let mut pieces: Vec<f32> = Vec::new();
    for (offset, frames) in [(0, 5), (5, 6), (11, 20), (31, 1)] {
        let tick = (offset == 0).then(|| Tick::free(32));
        let frame = Frame {
            frames,
            offset,
            tick,
            ..period(0)
        };
        pieces.extend(
            call(module.as_mut(), frame, &ins, &params)
                .audio
                .swap_remove(1),
        );
    }
    assert!(pieces
        .iter()
        .map(|x| x.to_bits())
        .eq(whole.iter().map(|x| x.to_bits())));
}

#[test]
fn held_saw_is_bit_identical_to_the_scalar_path() {
    // A signed-zero slope changes the route, not the tuning.
    let scalar = Slope {
        from: -0.0,
        to: 0.0,
    };
    for rate in RATES {
        for pitch in [0.0, 45.0, 63.125, 127.0, f32::NAN, f32::INFINITY] {
            let held = render(rate, SAW, flat(pitch), flat(0.0), 67);
            let moving = render(rate, SAW, flat(pitch), scalar, 67);
            assert!(
                held.iter()
                    .map(|x| x.to_bits())
                    .eq(moving.iter().map(|x| x.to_bits())),
                "rate {rate}, pitch {pitch}",
            );
        }
    }
}

#[test]
fn a_tune_ramp_follows_the_per_sample_frequency() {
    let tune = Slope {
        from: -12.0,
        to: 12.0,
    };
    let mut phase: f64 = 0.0;
    for (i, sample) in render(48_000, SINE, flat(60.0), tune, 1).iter().enumerate() {
        assert!(
            (f64::from(*sample) - (TAU * phase).sin()).abs() <= 1e-6,
            "tune ramp {i}"
        );
        phase += frequency(48.0 + 24.0 * (i + 1) as f64 / 32.0) / 48_000.0;
    }
}

#[test]
fn hostile_pitch_values_stay_finite_and_the_next_period_recovers() {
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        1e30,
        -1e30,
        f32::MAX,
    ] {
        for wave in [SINE, SAW, SQUARE, TRIANGLE] {
            let mut module = build(&def("purloom.osc"), 48_000, &[wave, 0.0]);
            for pitch in [bad, 60.0, bad, 60.0] {
                let ins = [control_in(flat(pitch)), silent()];
                let out = call(module.as_mut(), period(0), &ins, &[flat(wave), flat(0.0)]);
                assert!(
                    out.audio[1].iter().all(|x| x.abs() <= 1.0 + 1e-6),
                    "{bad} {wave}"
                );
            }
        }
    }
}

#[test]
fn a_pitch_sum_that_is_not_finite_reads_as_zero_semitones() {
    for to in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        for wave in [SINE, SAW, SQUARE, TRIANGLE] {
            let want = render(48_000, wave, flat(0.0), flat(0.0), 4);
            let got = render(48_000, wave, Slope { from: 0.0, to }, flat(0.0), 4);
            assert_eq!(got, want, "{to} {wave}");
        }
    }
}

#[test]
fn above_the_nyquist_pitch_the_step_stops_at_half_a_cycle_and_every_wave_is_silent() {
    for rate in RATES {
        for wave in [SINE, SAW, SQUARE, TRIANGLE] {
            let out = render(rate, wave, flat(127.0), flat(24.0), 4);
            assert!(out.iter().all(|x| x.abs() <= 1e-6), "{rate} {wave}");
        }
    }
}

#[test]
fn a_wave_parameter_change_takes_effect_at_the_next_period_start() {
    let ins = [control_in(flat(57.0)), silent()];
    for wave in [SAW, SQUARE, TRIANGLE] {
        let mut module = build(&def("purloom.osc"), 48_000, &[SINE, 0.0]);
        let params = [
            Slope {
                from: SINE,
                to: wave,
            },
            flat(0.0),
        ];
        let switched: Vec<f32> = (0..40)
            .flat_map(|k| {
                call(module.as_mut(), period(32 * k), &ins, &params)
                    .audio
                    .swap_remove(1)
            })
            .collect();
        let direct = render(48_000, wave, flat(57.0), flat(0.0), 40);
        let bits = |samples: &[f32]| samples.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        assert!(bits(&switched) == bits(&direct), "{wave}");
    }
}

#[test]
fn the_oscillator_keeps_the_module_contract_over_changing_waves_and_tunes() {
    let setup = |rig: &mut Rig| {
        rig.set_param(0, &[0.0, 1.0, 2.0, 3.0, 1.0]);
        rig.set_param(1, &[0.0, 7.0, -12.0, 3.5, 24.0, -24.0]);
    };
    Case::new(def("purloom.osc"), 3000, &setup)
        .stateful()
        .check();
}
