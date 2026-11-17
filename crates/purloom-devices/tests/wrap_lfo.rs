mod common;
mod wrap_support;

use purloom_devices::modulator::LfoWave::{self, SawDown, SawUp, Sine, Square, Triangle};
use purloom_devices::modulator::{LfoSource, Tick};
use purloom_devices::{Dir, Domain, ScopeCap, Unit};
use wrap_support::*;

const KIND: &str = "purloom.lfo";
const WAVES: [LfoWave; 5] = [Sine, Triangle, SawUp, SawDown, Square];

fn direct(rate: u32, plan: &Plan) -> Vec<f32> {
    let mut source = LfoSource::new(rate as f32);
    let periods = plan.values.iter().zip(&plan.beats);
    let mut run = |(v, &beats): (&Vec<f32>, &f64)| {
        source.set_rate(rate_of(v));
        source.set_wave(WAVES[v[3] as usize]);
        source.set_phase_offset(v[4]);
        source.set_polarity(polarity_of(v[5]));
        source.advance(Tick::new(32, beats))
    };
    periods.map(&mut run).collect()
}

fn shape(wave: usize, t: f64) -> f64 {
    match wave {
        0 => (std::f64::consts::TAU * t).sin(),
        1 => 1.0 - 4.0 * ((t + 0.25).rem_euclid(1.0) - 0.5).abs(),
        2 => 2.0 * t - 1.0,
        3 => 1.0 - 2.0 * t,
        _ if t < 0.5 => 1.0,
        _ => -1.0,
    }
}

#[test]
fn the_description_is_the_contract() {
    let ports = [("out", Domain::Control, Dir::Out, Unit::Bipolar)];
    let rows = [
        row("rate", Unit::Hertz, 0.01, 50.0, 1.0, EXP),
        row("sync", Unit::Unitless, 0.0, 1.0, 0.0, stepped(2)),
        row("beats", Unit::Beats, 0.0625, 64.0, 1.0, EXP),
        row("wave", Unit::Unitless, 0.0, 4.0, 0.0, stepped(5)),
        row("phase", Unit::Unitless, 0.0, 1.0, 0.0, LIN),
        row("polarity", Unit::Unitless, 0.0, 1.0, 1.0, stepped(2)),
    ];
    table(KIND, ScopeCap::Either, 3, &ports, &rows);
}

#[test]
fn every_period_equals_the_direct_source() {
    equals_direct(KIND, (0, 0), false, &direct);
}

#[test]
fn free_running_waves_follow_the_closed_forms() {
    let def = module(KIND);
    for rate in RATES {
        for wave in 0..5 {
            let set = [("rate", 7.25), ("wave", wave as f32), ("phase", 0.3)];
            let plan = fixed(&def, rate, 400, &set);
            let got = run(&def, rate, &plan);
            for (out, (_, fraction)) in got.iter().zip(free_phases(7.25, rate, 400)) {
                let t = (fraction + f64::from(0.3f32)).rem_euclid(1.0);
                assert!(
                    (f64::from(*out) - shape(wave, t)).abs() < 2e-6,
                    "{rate} {wave}"
                );
            }
        }
    }
}

#[test]
fn stepped_values_decode_by_nearest_level_and_clamp() {
    let keys = [("wave", 4.0), ("sync", 1.0), ("polarity", 1.0)];
    decodes(KIND, &[("rate", 25.0)], &keys);
}

rules!(lfo, "purloom.lfo", "purloom.random", false);
