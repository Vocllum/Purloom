mod common;
mod wrap_support;

use purloom_devices::modulator::FollowerSource;
use purloom_devices::{Dir, Domain, ScopeCap, Unit};
use wrap_support::*;

const KIND: &str = "purloom.follower";

fn direct(rate: u32, plan: &Plan) -> Vec<f32> {
    let mut source = FollowerSource::new(rate as f32);
    let rows = plan.values.iter().zip(plan.audio.chunks(32));
    let mut run = |(v, block): (&Vec<f32>, &[f32])| {
        source.set_attack(v[0]);
        source.set_release(v[1]);
        source.set_gain(v[2]);
        source.process(block)
    };
    rows.map(&mut run).collect()
}

#[test]
fn the_description_is_the_contract() {
    let ports = [
        ("in", Domain::Audio, Dir::In, Unit::Unitless),
        ("out", Domain::Control, Dir::Out, Unit::Unitless),
    ];
    let rows = [
        row("attack", Unit::Seconds, 0.001, 10.0, 0.01, EXP),
        row("release", Unit::Seconds, 0.001, 10.0, 0.1, EXP),
        row("gain", Unit::Ratio, 0.0, 16.0, 1.0, LIN),
    ];
    table(KIND, ScopeCap::Either, 6, &ports, &rows);
}

#[test]
fn every_period_equals_the_direct_source() {
    equals_direct(KIND, (0, 0), true, &direct);
}

#[test]
fn a_step_in_follows_the_one_pole_closed_forms() {
    let def = module(KIND);
    let (attack, release) = (0.005f32, 0.05f32);
    for rate in RATES {
        let set = [("attack", attack), ("release", release), ("gain", 2.0)];
        let mut plan = fixed(&def, rate, 200, &set);
        plan.audio = (0..200 * 32)
            .map(|n| if n < 3_200 { 0.25 } else { 0.0 })
            .collect();
        let got = run(&def, rate, &plan);
        let seconds = |t: f32| f64::from(t) * f64::from(rate);
        let rising = |n: f64| 0.5 * (1.0 - (-n / seconds(attack)).exp());
        for (period, out) in got.iter().enumerate() {
            let n = ((period + 1) * 32) as f64;
            let falling = rising(3_200.0) * (-(n - 3_200.0) / seconds(release)).exp();
            let want = if period < 100 { rising(n) } else { falling };
            assert!((f64::from(*out) - want).abs() < 1e-6, "{rate} {period}");
        }
    }
}

#[test]
fn a_short_input_integrates_silence_like_zeros() {
    let def = module(KIND);
    let set = [("attack", 0.001), ("release", 0.05)];
    let mut short = fixed(&def, 48_000, 200, &set);
    short.audio = vec![0.5; 100 * 32];
    let mut zeros = short.clone();
    zeros.audio.resize(200 * 32, 0.0);
    let got = run(&def, 48_000, &short);
    same("short", &got, &run(&def, 48_000, &zeros));
    assert!(got[199] < got[99] / 2.0);
}

#[test]
fn a_huge_sample_is_limited_and_a_non_finite_one_reads_as_silence() {
    let def = module(KIND);
    for huge in [f32::MAX, -1e30, f32::INFINITY, -f32::INFINITY, f32::NAN] {
        let mut plan = fixed(&def, 48_000, 3_000, &[]);
        plan.audio = vec![0.5; 3_000 * 32];
        plan.audio[5] = huge;
        let mut limited = plan.clone();
        limited.audio[5] = if huge.is_finite() {
            huge.signum() * 16.0
        } else {
            0.0
        };
        let got = run(&def, 48_000, &plan);
        assert!(got[2_999] < 1.0, "{huge}");
        same("limit", &got, &direct(48_000, &limited));
    }
}

rules!(follower, "purloom.follower", "purloom.lfo", true);
