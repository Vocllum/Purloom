mod common;
mod wrap_support;

use purloom_devices::modulator::{
    MacroSource, Polarity, RandomMode, RandomSource, StepSource, Tick,
};
use purloom_devices::{Dir, Domain, ScopeCap, Unit};
use wrap_support::*;

fn seed(instance: u64, voice: u16) -> u64 {
    instance.wrapping_mul(65_536).wrapping_add(u64::from(voice))
}

fn random_direct(rate: u32, plans: &[&Plan], seeds: &[u64]) -> Vec<f32> {
    let mut source = RandomSource::new(rate as f32, seeds[0]);
    let modes = [RandomMode::SampleHold, RandomMode::Smooth];
    let mut out = Vec::new();
    for (plan, &next) in plans.iter().zip(seeds) {
        source.set_seed(next);
        for (v, &beats) in plan.values.iter().zip(&plan.beats) {
            source.set_rate(rate_of(v));
            source.set_mode(modes[usize::from(v[3] >= 0.5)]);
            source.set_polarity(polarity_of(v[4]));
            out.push(source.advance(Tick::new(32, beats)));
        }
    }
    out
}

fn step_direct(rate: u32, plan: &Plan) -> Vec<f32> {
    let mut source = StepSource::new(rate as f32, 1).unwrap();
    let periods = plan.values.iter().zip(&plan.beats);
    let mut run = |(v, &beats): (&Vec<f32>, &f64)| {
        source.set_rate(rate_of(v));
        source.set_length(v[3] as usize);
        source.set_glide(v[4]);
        source.set_polarity(polarity_of(v[5]));
        (0..64).for_each(|index| source.set_step(index, v[6 + index]));
        source.advance(Tick::new(32, beats))
    };
    periods.map(&mut run).collect()
}

fn macro_direct(_: u32, plan: &Plan) -> Vec<f32> {
    let mut source = MacroSource::new(Polarity::Bipolar, 0.0);
    let mut run = |v: &Vec<f32>| {
        source.set_polarity(polarity_of(v[1]));
        source.set_value(v[0]);
        source.output()
    };
    plan.values.iter().map(&mut run).collect()
}

fn timing() -> Vec<Row> {
    vec![
        row("rate", Unit::Hertz, 0.01, 50.0, 1.0, EXP),
        row("sync", Unit::Unitless, 0.0, 1.0, 0.0, stepped(2)),
        row("beats", Unit::Beats, 0.0625, 64.0, 1.0, EXP),
    ]
}

#[test]
fn the_descriptions_are_the_contract() {
    let switch = |id: &str, default| row(id, Unit::Unitless, 0.0, 1.0, default, stepped(2));
    let out = |unit| [("out", Domain::Control, Dir::Out, unit)];
    let (bipolar, plain) = (out(Unit::Bipolar), out(Unit::Unitless));
    let mut rows = timing();
    rows.extend([switch("mode", 0.0), switch("polarity", 1.0)]);
    table("purloom.random", ScopeCap::Either, 2, &bipolar, &rows);
    let mut rows = timing();
    rows.push(row("length", Unit::Unitless, 1.0, 64.0, 16.0, stepped(64)));
    rows.push(row("glide", Unit::Unitless, 0.0, 1.0, 0.0, LIN));
    rows.push(switch("polarity", 0.0));
    for n in 1..=64 {
        rows.push(row(&format!("step{n}"), Unit::Unitless, 0.0, 1.0, 0.0, LIN));
    }
    table("purloom.step", ScopeCap::Either, 2, &plain, &rows);
    let value = row("value", Unit::Bipolar, -1.0, 1.0, 0.0, LIN);
    let rows = [value, switch("polarity", 1.0)];
    table("purloom.macro", ScopeCap::Global, 1, &bipolar, &rows);
}

#[test]
fn random_equals_the_direct_source_seeded_from_instance_and_voice() {
    for id in [(7, 3), (1 << 48, 1), (u64::MAX, u16::MAX)] {
        let direct = |rate, plan: &Plan| random_direct(rate, &[plan], &[seed(id.0, id.1)]);
        equals_direct("purloom.random", id, false, &direct);
    }
}

#[test]
fn random_seeds_differ_by_instance_and_voice_and_repeat_for_one_instance() {
    let def = module("purloom.random");
    let plan = fixed(&def, 48_000, 100, &[]);
    let run = |id| {
        let mut m = build_as(&def, 48_000, &plan.values[0], id);
        drive(m.as_mut(), &def, &plan, None)
    };
    same("repeat", &run((5, 1)), &run((5, 1)));
    let mut firsts: Vec<u32> = (1..=8)
        .flat_map(|i| (0..4).map(move |v| (i, v)))
        .map(|id| run(id)[0].to_bits())
        .collect();
    firsts.sort_unstable();
    firsts.dedup();
    assert_eq!(firsts.len(), 32);
}

#[test]
fn adopting_keeps_the_phase_and_the_own_seed() {
    let def = module("purloom.random");
    let head = plan(&def, 48_000, 150, 9, false);
    let tail = plan(&def, 48_000, 150, 10, false);
    let mut old = build_as(&def, 48_000, &head.values[0], (1, 0));
    drive(old.as_mut(), &def, &head, None);
    let mut new = build_as(&def, 48_000, &tail.values[0], (2, 0));
    assert!(new.adopt(&mut *old));
    let want = random_direct(48_000, &[&head, &tail], &[seed(1, 0), seed(2, 0)]);
    let got = drive(new.as_mut(), &def, &tail, None);
    same("adopt", &got, &want[150..]);
}

#[test]
fn step_equals_the_direct_source() {
    equals_direct("purloom.step", (0, 0), false, &step_direct);
}

fn check_steps(rate: u32, heights: &[f32], hz: f32, periods: usize, glide: f32, unipolar: bool) {
    let (def, count) = (module("purloom.step"), heights.len());
    let polarity = if unipolar { 0.0 } else { 1.0 };
    let set = [
        ("rate", hz),
        ("length", count as f32),
        ("glide", glide),
        ("polarity", polarity),
    ];
    let mut plan = fixed(&def, rate, periods, &set);
    for row in &mut plan.values {
        row[6..6 + count].copy_from_slice(heights);
    }
    let got = run(&def, rate, &plan);
    let phases = free_phases(f64::from(hz), rate, periods);
    for (period, (out, (cycle, fraction))) in got.iter().zip(phases).enumerate() {
        let (now, before) = (cycle as usize % count, (cycle as usize + count - 1) % count);
        let ramp = if glide > 0.0 {
            (fraction / f64::from(glide)).min(1.0)
        } else {
            1.0
        };
        let (to, from) = (f64::from(heights[now]), f64::from(heights[before]));
        let height = from + (to - from) * ramp;
        let want = if unipolar { height } else { height * 2.0 - 1.0 };
        assert!(
            (f64::from(*out) - want).abs() < 2e-6,
            "{rate} {count} {period}"
        );
    }
}

#[test]
fn steps_follow_the_table_with_and_without_glide() {
    let few = [0.2f32, 0.9, 0.0, 0.55, 1.0];
    let all: Vec<f32> = (1..=64).map(|n| n as f32 / 64.0).collect();
    for rate in RATES {
        check_steps(rate, &few, 9.0, 600, 0.5, false);
        check_steps(rate, &all, 50.0, 4_000, 0.0, true);
    }
}

#[test]
fn macro_equals_the_direct_source_and_clamps_to_its_polarity() {
    equals_direct("purloom.macro", (0, 0), false, &macro_direct);
    let def = module("purloom.macro");
    let plan = plan(&def, 48_000, PERIODS, 4, false);
    let clamp = |v: &Vec<f32>| v[0].clamp(if v[1] >= 0.5 { -1.0 } else { 0.0 }, 1.0);
    let want: Vec<f32> = plan.values.iter().map(clamp).collect();
    same("clamp", &run(&def, 48_000, &plan), &want);
}

#[test]
fn stepped_values_decode_by_nearest_level_and_clamp() {
    let rate = ("rate", 25.0);
    let modes = [("sync", 1.0), ("mode", 1.0), ("polarity", 1.0)];
    decodes("purloom.random", &[rate], &modes);
    let heights = [("step1", 0.1), ("step2", 0.9), ("step3", 0.4)];
    let keys = [("sync", 1.0), ("length", 64.0), ("polarity", 1.0)];
    decodes("purloom.step", &[&[rate], &heights[..]].concat(), &keys);
    decodes("purloom.macro", &[("value", -0.5)], &[("polarity", 1.0)]);
}

#[test]
fn a_short_values_list_reads_as_zero_and_a_long_one_is_ignored() {
    let def = module("purloom.macro");
    let mut plan = fixed(&def, 48_000, 1, &[]);
    plan.beats.clear();
    let held = |values: &[f32]| {
        let mut m = build(&def, 48_000, values);
        drive(m.as_mut(), &def, &plan, None)[0]
    };
    assert_eq!(
        [held(&[]), held(&[-0.5]), held(&[-0.5, 1.0])],
        [0.0, 0.0, -0.5]
    );
    assert_eq!(held(&[-0.5, 1.0, 9.0, 9.0]), -0.5);
}

rules!(random, "purloom.random", "purloom.lfo", false);
rules!(step, "purloom.step", "purloom.lfo", false);
rules!(macro_, "purloom.macro", "purloom.lfo", false);
