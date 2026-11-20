mod compile_common;
mod compile_graph_common;

use std::sync::{atomic::Ordering, Arc};

use compile_common::{constant_stereo, samples, Studio, BUDGET};
use compile_graph_common::{
    heavy, poly_budget_project, registry, Bench, AUDIO_IN, AUDIO_OUT, NOTES_IN, POLY_BUILDS,
    POLY_STATE, POLY_VOICES, PORTS,
};
use purloom_core::{Command, DeviceId, Tempo, TempoMap, Tick};
use purloom_devices::{Event, ModuleRegistry};
use purloom_engine::{
    compile, compile_with_edge_fade, prepare_assets, Compiled, Diagnostic, DiagnosticKind, Engine,
    EngineConfig, GraphDiag, Processor, RenderPlan, Subject, EVENT_CAP_GLOBAL, EVENT_CAP_VOICE,
    MAX_PLAN_BYTES,
};

const RATE: u32 = 48_000;

fn compiled(studio: &Studio, registry: &ModuleRegistry) -> Compiled {
    let mut store = studio.store(BUDGET);
    prepare_assets(&studio.project, &mut store, RATE).unwrap();
    compile_with_edge_fade(&studio.project, &store, registry, RATE, 0.0).unwrap()
}

fn clip_with_gain(frames: usize, stored: f64) -> Studio {
    let mut studio = Studio::new();
    let asset = studio.float("one.wav", &constant_stereo(1.0, 1.0, frames), 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, frames as i64);
    studio.device(track, "purloom.gain", 1, true, &[("gain_db", stored)]);
    studio
}

#[test]
fn graph_buses_carry_handles_that_resolve_leaf_keys_and_exposed_aliases_to_slots() {
    let mut bench = Bench::new();
    let (suites, gain, _) = bench.nested(2, (1.0, 1.0));
    let peq = bench.leaf(None, "purloom.peq", &[]);
    bench.expose(suites[1], "level", gain, "gain_db");
    bench.expose(suites[0], "master", suites[1], "level");
    bench.studio.track();
    let compiled = compiled(&bench.studio, &registry());
    let buses = compiled.plan.buses();
    assert!(buses[0].graph.is_some() && buses[0].chain.is_empty());
    assert!(buses[1].graph.is_none() && buses[1].chain.is_empty());
    assert_eq!(
        compiled.live.keys().copied().collect::<Vec<_>>(),
        [bench.track.0]
    );
    let handle = &compiled.live[&bench.track.0];
    assert!(Arc::ptr_eq(
        &handle.bank,
        &buses[0].live.as_ref().unwrap().bank
    ));
    let slot = |device: DeviceId, key| handle.map.slot(device.0, key);
    let leaf = slot(gain, "gain_db").unwrap();
    assert_eq!(
        (slot(suites[1], "level"), slot(suites[0], "master")),
        (Some(leaf), Some(leaf))
    );
    assert_eq!(
        (slot(suites[0], "level"), slot(gain, "nothing")),
        (None, None)
    );
    assert_eq!(handle.map.slot(peq.0 + 1_000, "freq"), None);
    let mut slots = ["freq", "q", "gain_db"]
        .map(|key| slot(peq, key).unwrap())
        .to_vec();
    slots.push(leaf);
    slots.sort_unstable();
    slots.dedup();
    assert_eq!(slots.len(), 4);
}

fn render_with_edit(studio: &Studio, edit: Option<f32>) -> Vec<f32> {
    let compiled = compiled(studio, &ModuleRegistry::builtin());
    let (track, device) = (
        studio.project.tracks()[0].id,
        studio.project.tracks()[0].devices[0].id,
    );
    let handle = compiled.live[&track.0].clone();
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    if let Some(value) = edit {
        handle
            .bank
            .set(handle.map.slot(device.0, "gain_db").unwrap(), value);
    }
    engine.play().unwrap();
    let mut heard = vec![0.0; 2 * 6_000];
    for block in heard.chunks_mut(128) {
        processor.process(block);
    }
    heard
}

#[test]
fn a_parameter_edit_through_the_bank_slews_to_what_a_recompile_starts_at() {
    let edited = render_with_edit(&clip_with_gain(6_000, 0.2), Some(0.8));
    let recompiled = render_with_edit(&clip_with_gain(6_000, 0.8), None);
    let to_gain = |stored: f64| 10f64.powf((-120.0 + 144.0 * stored) / 20.0) as f32;
    let (low, high) = (to_gain(0.2), to_gain(0.8));
    let left: Vec<f32> = edited.chunks(2).map(|frame| frame[0]).collect();
    assert!(left.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(left[0] >= low && left[0] < high && left[200] > low && left[200] < high);
    assert_eq!(&edited[2_000..], &recompiled[2_000..]);
    assert!((recompiled[10_000] - high).abs() < high * 1e-4);
}

#[test]
fn the_beat_map_follows_the_tempo_map() {
    let mut studio = clip_with_gain(500, 0.5);
    let half = Tempo::from_bpm(60).unwrap();
    let changes = [(Tick::from_beats(4), half)];
    let tempo_map = TempoMap::new(Tempo::from_bpm(120).unwrap(), &changes).unwrap();
    studio.run(Command::SetTempoMap { tempo_map });
    let beats = compiled(&studio, &ModuleRegistry::builtin())
        .plan
        .beats()
        .clone();
    assert_eq!(
        [0, 24_000, 96_000, 144_000].map(|frame| beats.at(frame)),
        [0.0, 1.0, 4.0, 5.0]
    );
    assert!((beats.at(120_000) - 4.5).abs() < 1e-9);
}

fn block(processor: &mut Processor, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let mut out = vec![0.0; frames * 2];
    processor.process(&mut out);
    (
        out.chunks(2).map(|f| f[0]).collect(),
        out.chunks(2).map(|f| f[1]).collect(),
    )
}

#[test]
fn the_grid_and_the_beats_follow_play_seek_stop_and_loop_wrap() {
    let mut bench = Bench::new();
    bench.leaf(None, "test.probe", &[]);
    let plan = compiled(&bench.studio, &registry()).plan;
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    let beat = |frame: f32| frame / 24_000.0;
    engine.play().unwrap();
    let (grid, beats) = block(&mut processor, 64);
    assert_eq!((grid[0], grid[63]), (0.0, 63.0));
    assert_eq!((beats[0], beats[32]), (beat(32.0), beat(64.0)));
    engine.seek(10_001).unwrap();
    let (grid, beats) = block(&mut processor, 40);
    assert_eq!((grid[0], grid[39]), (10_001.0, 10_040.0));
    assert_eq!(
        (beats[0], beats[14], beats[15]),
        (beat(10_016.0), beat(10_016.0), beat(10_048.0))
    );
    engine.stop().unwrap();
    let (grid, beats) = block(&mut processor, 64);
    assert_eq!((grid[0], beats[0]), (10_041.0, beat(10_048.0)));
    assert!(beats[7..].iter().all(|&b| b == beat(10_041.0)));
    engine.play().unwrap();
    let (grid, beats) = block(&mut processor, 8);
    assert_eq!(
        (grid[0], beats[0], beats[7]),
        (10_041.0, beat(10_048.0), beat(10_080.0))
    );
    engine.set_loop(Some(10_100..10_200)).unwrap();
    let (grid, beats) = block(&mut processor, 200);
    let wrap = (1..grid.len()).find(|&i| grid[i] < grid[i - 1]).unwrap();
    assert_eq!(grid[wrap - 1..wrap + 2], [10_199.0, 10_100.0, 10_101.0]);
    assert_eq!(
        [wrap - 1, wrap, wrap + 11, wrap + 12].map(|i| beats[i]),
        [10_200.0, 10_112.0, 10_112.0, 10_144.0].map(beat)
    );
}

#[test]
fn a_track_with_an_unknown_device_still_runs_on_a_graph_with_a_handle() {
    let mut bench = Bench::new();
    let gain = bench.leaf(None, "purloom.gain", &[]);
    bench.leaf(None, "vendor.mystery", &[]);
    let compiled = compiled(&bench.studio, &ModuleRegistry::builtin());
    let bus = &compiled.plan.buses()[0];
    assert!(bus.graph.is_some() && bus.chain.is_empty());
    let handle = &compiled.live[&bench.track.0];
    assert!(handle.map.slot(gain.0, "gain_db").is_some());
}

fn heard(build: fn(&mut Bench)) -> Vec<f32> {
    let mut bench = Bench::new();
    let clip = constant_stereo(1.0, 1.0, 600);
    let asset = bench.studio.float("one.wav", &clip, 2, RATE);
    bench.studio.clip(bench.track, asset, 0, 0, 600);
    build(&mut bench);
    samples(compiled(&bench.studio, &registry()), RATE, 0, 600, 64)
}

#[test]
fn a_graph_without_nodes_still_applies_the_wires_it_keeps() {
    let identity = heard(|_| {});
    let quartered = heard(|bench| {
        let suite = bench.suite(None, &PORTS);
        let gain = bench.leaf(Some(suite), "purloom.gain", &[]);
        bench.pipe(suite, gain, (0.5, 0.5));
        bench.enabled(gain, false);
    });
    let two_in = heard(|bench| {
        let suite = bench.suite(None, &PORTS);
        let shape = [("a", AUDIO_IN), ("b", AUDIO_IN), ("out", AUDIO_OUT)];
        let node = bench.suite(Some(suite), &shape);
        bench.wire(suite, (None, "in"), (Some(node), "a"), 1.0);
        bench.wire(suite, (Some(node), "out"), (None, "out"), 1.0);
        bench.enabled(node, false);
    });
    let unknown = heard(|bench| {
        let suite = bench.suite(None, &PORTS);
        let node = bench.leaf(Some(suite), "vendor.mystery", &[]);
        bench.pipe(suite, node, (1.0, 1.0));
    });
    assert!(identity.iter().any(|sample| *sample != 0.0));
    let scaled: Vec<f32> = identity.iter().map(|sample| sample * 0.25).collect();
    assert!(
        quartered == scaled,
        "the wires of 0.5 and 0.5 give a quarter"
    );
    assert!(two_in.iter().chain(&unknown).all(|sample| *sample == 0.0));
}

#[test]
fn samples_that_the_graph_silences_still_count_in_the_stats_of_the_processor() {
    let mut bench = Bench::new();
    bench.leaf(None, "test.nan", &[]);
    let plan = compiled(&bench.studio, &registry()).plan;
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![1.0; 200];
    processor.process(&mut out);
    assert!(out.iter().all(|sample| *sample == 0.0));
    assert_eq!(processor.stats().sanitized, 200);
    let next = compiled(&bench.studio, &registry()).plan;
    engine.swap_plan(next).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 300);
}

#[test]
fn only_the_plain_pass_through_goes_without_a_graph() {
    let identity = heard(|_| {});
    let doubled = heard(|bench| {
        let suite = bench.suite(None, &PORTS);
        for _ in 0..2 {
            bench.wire(suite, (None, "in"), (None, "out"), 1.0);
        }
    });
    let from_notes = heard(|bench| {
        let ports = [("in", AUDIO_IN), ("out", AUDIO_OUT), ("notes", NOTES_IN)];
        let suite = bench.suite(None, &ports);
        bench.wire(suite, (None, "notes"), (None, "out"), 1.0);
    });
    let twice: Vec<f32> = identity.iter().map(|sample| sample * 2.0).collect();
    assert!(identity.iter().any(|sample| *sample != 0.0));
    assert!(doubled == twice, "two wires of 1 give twice the signal");
    assert!(from_notes.iter().all(|sample| *sample == 0.0));
}

#[test]
fn the_stats_add_up_the_samples_that_every_graph_bus_silences() {
    let mut bench = Bench::new();
    bench.leaf(None, "test.nan", &[]);
    let second = bench.studio.track();
    bench.studio.device(second, "test.nan", 1, true, &[]);
    let plan = compiled(&bench.studio, &registry()).plan;
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![1.0; 200];
    processor.process(&mut out);
    assert_eq!(processor.stats().sanitized, 400);
    let next = compiled(&bench.studio, &registry()).plan;
    engine.swap_plan(next).unwrap();
    processor.process(&mut out[..100]);
    assert_eq!(processor.stats().sanitized, 600);
}

fn emit_and_hear() -> RenderPlan {
    let mut bench = Bench::new();
    let suite = bench.suite(None, &[("out", AUDIO_OUT)]);
    let emit = bench.leaf(Some(suite), "test.emit", &[]);
    let hear = bench.leaf(Some(suite), "test.hear", &[]);
    bench.wire(suite, (Some(emit), "ev"), (Some(hear), "ev"), 1.0);
    bench.wire(suite, (Some(hear), "out"), (None, "out"), 1.0);
    compiled(&bench.studio, &registry()).plan
}

fn after_a_block_of_play(interrupt: impl FnOnce(&mut Engine)) -> Vec<f32> {
    let config = EngineConfig::new(RATE);
    let (mut engine, mut processor) = Engine::new(config, emit_and_hear()).unwrap();
    engine.play().unwrap();
    block(&mut processor, 64);
    interrupt(&mut engine);
    block(&mut processor, 2_000).0
}

#[test]
fn a_stop_drops_the_events_a_graph_still_holds() {
    let played = after_a_block_of_play(|_| {});
    assert!(played[..900].iter().all(|sample| *sample == 0.0));
    assert!(played[1_000..].iter().all(|sample| *sample > 0.0));
    let stopped = after_a_block_of_play(|engine| engine.stop().unwrap());
    assert!(stopped.iter().all(|sample| *sample == 0.0));
}

#[test]
fn a_seek_drops_the_events_a_graph_still_holds() {
    let sought = after_a_block_of_play(|engine| engine.seek(0).unwrap());
    assert!(sought.iter().all(|sample| *sample == 0.0));
}

#[test]
fn a_swapped_in_module_that_cannot_adopt_restarts_cold() {
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), emit_and_hear()).unwrap();
    engine.play().unwrap();
    let warm = block(&mut processor, 2_000).0;
    assert!(warm[1_100..].iter().all(|sample| *sample > 0.0));
    engine.swap_plan(emit_and_hear()).unwrap();
    let cold = block(&mut processor, 2_000).0;
    assert!(cold[..900].iter().all(|sample| *sample == 0.0));
    assert!(cold[1_100..].iter().all(|sample| *sample > 0.0));
}

#[test]
fn a_swap_keeps_the_grid_that_ran_on_through_a_stop() {
    let mut bench = Bench::new();
    bench.leaf(None, "test.probe", &[]);
    let plan = || compiled(&bench.studio, &registry()).plan;
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan()).unwrap();
    engine.play().unwrap();
    block(&mut processor, 64);
    engine.stop().unwrap();
    block(&mut processor, 64);
    engine.swap_plan(plan()).unwrap();
    assert_eq!(block(&mut processor, 8).0[0], 128.0);
}

#[test]
fn expanded_voices_share_the_project_budget_in_project_order() {
    let (mut studio, tracks, registry) = poly_budget_project();
    let [first, second, identity, oversized, third, gain] = tracks;
    let old_event_bytes = (EVENT_CAP_GLOBAL * std::mem::size_of::<Event>()) as u64;
    let old_node_bytes = 12 << 10;
    let old_gain_state = registry
        .module("purloom.gain", 1)
        .unwrap()
        .description
        .caps
        .state_bytes;
    let old_cost = 7 * u64::from(POLY_STATE)
        + 11 * (old_node_bytes + old_event_bytes)
        + old_node_bytes
        + u64::from(old_gain_state);
    assert!(old_cost < MAX_PLAN_BYTES);

    let diagnose = |track, reason| {
        Diagnostic::new(
            Subject::Track(track),
            DiagnosticKind::Graph(GraphDiag::TooLarge(reason)),
        )
    };
    let store = studio.store(BUDGET);
    let built = compile(&studio.project, &store, &registry, RATE).unwrap();
    let buses = built.plan.buses();
    let on_graph: Vec<bool> = buses.iter().map(|bus| bus.graph.is_some()).collect();
    assert_eq!(on_graph, [true, true, false, false, false, true]);
    assert!(buses[2..5]
        .iter()
        .all(|bus| bus.chain.is_empty() && bus.live.is_none()));
    assert_eq!(
        built.diagnostics,
        [diagnose(oversized, "bytes"), diagnose(third, "project")]
    );
    assert_eq!(
        built.live.keys().copied().collect::<Vec<_>>(),
        [first.0, second.0, gain.0]
    );
    assert_eq!(
        built.costs.keys().copied().collect::<Vec<_>>(),
        [first.0, second.0, gain.0]
    );
    assert_eq!(buses[2].id, identity.0);
    let voice_bytes = (EVENT_CAP_VOICE + 1) * std::mem::size_of::<Event>();
    let expanded =
        POLY_VOICES as u64 * (u64::from(POLY_STATE) + 2 * (old_node_bytes + voice_bytes as u64));
    assert!(built.costs[&first.0] >= expanded);
    assert_eq!(built.costs[&first.0], built.costs[&second.0]);
    assert!(built.costs.values().sum::<u64>() <= MAX_PLAN_BYTES);
    assert_eq!(POLY_BUILDS.load(Ordering::Relaxed), 2 * POLY_VOICES);

    studio.run(Command::MoveTrack {
        id: third,
        position: 0,
    });
    let reordered = compile(&studio.project, &store, &registry, RATE).unwrap();
    assert_eq!(
        reordered.diagnostics,
        [diagnose(second, "project"), diagnose(oversized, "bytes")]
    );
    assert_eq!(
        reordered.costs,
        [
            (first.0, built.costs[&first.0]),
            (third.0, built.costs[&second.0]),
            (gain.0, built.costs[&gain.0])
        ]
        .into()
    );
}

fn compiled_after_a_gain(state: u32, events: bool) -> Compiled {
    let mut bench = Bench::new();
    bench.leaf(None, "purloom.gain", &[]);
    let track = bench.studio.track();
    bench.studio.device(track, "test.heavy", 1, true, &[]);
    compiled(&bench.studio, &heavy(state, events))
}

#[test]
fn a_node_counts_its_ports_its_state_and_its_event_buffers_against_the_limit() {
    let baseline = compiled_after_a_gain(0, false);
    let buffers = ((EVENT_CAP_GLOBAL + 1) * std::mem::size_of::<Event>()) as u64;
    let room = MAX_PLAN_BYTES - baseline.costs.values().sum::<u64>();
    for (events, fitting) in [(false, room), (true, room - buffers)] {
        let fitting = fitting as u32;
        let admitted = compiled_after_a_gain(fitting, events);
        let refused = compiled_after_a_gain(fitting + 1, events);
        assert!(admitted.plan.buses()[1].graph.is_some(), "{events}");
        assert_eq!(admitted.costs.values().sum::<u64>(), MAX_PLAN_BYTES);
        assert!(refused.plan.buses()[1].graph.is_none(), "{events}");
    }
}
