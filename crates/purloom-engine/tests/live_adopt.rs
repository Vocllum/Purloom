mod common;
mod compile_common;
mod compile_graph_common;
mod live_common;

use common::{assert_same_bits, bits, config_at, noise, right, stereo, RATE};
use compile_graph_common::{registry, Bench};
use live_common::{once, play, Scene, BOOST, FRAMES, SWAP_AT};
use purloom_core::Command;
use purloom_engine::{compile, compile_track, Budget, Engine, PlanBus, RenderPlan};

const COLD: usize = SWAP_AT * 2;

fn chain_bus(from: usize) -> PlanBus {
    let pcm = stereo(&noise(FRAMES, 1), &noise(FRAMES, 2));
    let clip = common::clip(&pcm, from as i64, from as u64, (FRAMES - from) as u64);
    common::bus_with(1, vec![clip], vec![common::peq(RATE)], [1.0, 1.0])
}

#[test]
fn a_legacy_chain_restarts_cold_under_both_swap_kinds() {
    let plain = play(common::plan(vec![chain_bus(0)]), RATE, &[64], |_, _| {});
    let cold = play(
        common::plan(vec![chain_bus(SWAP_AT)]),
        RATE,
        &[64],
        |_, _| {},
    );
    let next = common::plan(vec![chain_bus(0)]);
    let by_plan = once(SWAP_AT, |engine| engine.swap_plan(next).unwrap());
    let whole = play(common::plan(vec![chain_bus(0)]), RATE, &[64], by_plan);
    let by_bus = once(SWAP_AT, |engine| {
        engine.swap_bus(RATE, chain_bus(0)).unwrap()
    });
    let one = play(common::plan(vec![chain_bus(0)]), RATE, &[64], by_bus);
    for (label, swapped) in [("plan", whole), ("bus", one)] {
        assert_same_bits(label, &plain.out[..COLD], &swapped.out[..COLD]);
        assert_same_bits(label, &cold.out[COLD..], &swapped.out[COLD..]);
        assert_ne!(
            bits(&plain.out[COLD..]),
            bits(&swapped.out[COLD..]),
            "{label}"
        );
    }
}

#[test]
fn silenced_samples_keep_adding_up_across_both_kinds_of_swap() {
    let mut bench = Bench::new();
    let nan = bench.leaf(None, "test.nan", &[]);
    let (mut studio, track, registry) = (bench.studio, bench.track, registry());
    let store = live_common::store(&studio, RATE);
    let plan = |studio: &compile_common::Studio| {
        compile(&studio.project, &store, &registry, RATE)
            .unwrap()
            .plan
    };
    let bus = |studio: &compile_common::Studio| {
        let mut budget = Budget::new();
        let built = compile_track(&studio.project, &store, &registry, RATE, track, &mut budget);
        built.unwrap().bus
    };
    let (mut engine, mut processor) = Engine::new(config_at(RATE), plan(&studio)).unwrap();
    engine.play().unwrap();
    let mut out = vec![1.0; 200];
    processor.process(&mut out);
    assert_eq!(processor.stats().sanitized, 200);
    engine.swap_bus(RATE, bus(&studio)).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 300);
    engine.swap_plan(plan(&studio)).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 400);
    studio.run(Command::RemoveDevice { id: nan });
    engine.swap_bus(RATE, bus(&studio)).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 400);
    engine.collect_retired();
    assert_eq!(engine.plans_in_flight(), 0);
}

#[test]
fn silenced_samples_add_up_over_every_adopted_bus_and_every_lost_graph() {
    let mut bench = Bench::new();
    let first = bench.track;
    bench.leaf(None, "test.nan", &[]);
    let second = bench.studio.track();
    let nan = bench.studio.device(second, "test.nan", 1, true, &[]);
    let (mut studio, registry) = (bench.studio, registry());
    let store = live_common::store(&studio, RATE);
    let plan = |studio: &compile_common::Studio| {
        compile(&studio.project, &store, &registry, RATE)
            .unwrap()
            .plan
    };
    let (mut engine, mut processor) = Engine::new(config_at(RATE), plan(&studio)).unwrap();
    engine.play().unwrap();
    let mut out = vec![1.0; 200];
    processor.process(&mut out);
    assert_eq!(processor.stats().sanitized, 400);
    engine.swap_plan(plan(&studio)).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 600);
    studio.run(Command::RemoveDevice { id: nan });
    engine.swap_plan(plan(&studio)).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 700);
    let mut budget = Budget::new();
    let built = compile_track(&studio.project, &store, &registry, RATE, first, &mut budget);
    engine.swap_bus(RATE, built.unwrap().bus).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 800);
}

#[test]
fn a_plan_swap_that_drops_the_first_bus_keeps_the_buses_after_it_sounding() {
    let rate = 48_000;
    let mut scene = Scene::new(rate);
    scene
        .studio
        .device(scene.tracks[2], "purloom.peq", 1, true, &BOOST);
    let old = scene.compiled().plan;
    let beats = old.beats().clone();
    let kept = vec![scene.bus(scene.tracks[1]), scene.bus(scene.tracks[2])];
    let next = RenderPlan::empty().with_buses(rate, kept).unwrap();
    let plain = play(scene.compiled().plan, rate, &[64], |_, _| {});
    let hook = once(SWAP_AT, |engine| {
        engine.swap_plan(next.with_beats(beats)).unwrap()
    });
    let swapped = play(old, rate, &[64], hook);
    assert_same_bits("right", &right(&plain.out), &right(&swapped.out));
    let after = &right(&plain.out)[SWAP_AT..];
    assert!(after.iter().any(|sample| sample.abs() > 0.1));
}
