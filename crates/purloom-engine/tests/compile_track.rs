mod common;
mod compile_common;
mod compile_graph_common;
mod live_common;

use std::cmp::Ordering;
use std::collections::BTreeMap;

use common::{assert_same_bits, bits, config_at};
use compile_common::Studio;
use compile_graph_common::{poly_budget_project, POLY_STATE, POLY_VOICES};
use live_common::{legacy_registry, store, world};
use purloom_audio_io::AssetStore;
use purloom_core::{Project, TrackId};
use purloom_devices::ModuleRegistry;
use purloom_engine::{
    compile, compile_track, render_offline, Budget, CompileError, Diagnostic, DiagnosticKind,
    Engine, EngineError, GraphDiag, HostControl, ParamMap, PlanBus, RenderPlan, Subject,
    TrackBuild, MAX_PLAN_BYTES,
};

const RATE: u32 = 48_000;
const SEEDS: [u64; 8] = [3, 11, 29, 47, 71, 97, 131, 173];

fn subject_then_kind(a: &Diagnostic, b: &Diagnostic) -> Ordering {
    a.subject.cmp(&b.subject).then_with(|| a.kind.cmp(&b.kind))
}

#[test]
fn compiling_every_track_alone_builds_the_plan_that_compile_builds() {
    let (mut sounding, mut audible, mut seen) = (0, 0, [0_usize; 6]);
    for registry in [ModuleRegistry::builtin(), legacy_registry()] {
        for seed in SEEDS {
            let studio = world(seed, RATE);
            let (project, store) = (&studio.project, store(&studio, RATE));
            let compiled = compile(project, &store, &registry, RATE).unwrap();
            let any_solo = project.tracks().iter().any(|track| track.mix.solo);
            let mut budget = Budget::new();
            let (mut buses, mut diagnostics) = (Vec::new(), Vec::new());
            let (mut live, mut costs) = (Vec::new(), BTreeMap::new());
            let (mut end, mut tail) = (0, 0);
            for track in project.tracks() {
                let build =
                    compile_track(project, &store, &registry, RATE, track.id, &mut budget).unwrap();
                let heard = if any_solo {
                    track.mix.solo
                } else {
                    !track.mix.mute
                };
                assert_eq!(build.heard, heard, "seed {seed}");
                assert!(build.live.is_some() || build.cost == 0, "seed {seed}");
                let kinds = [
                    build.bus.graph.is_some(),
                    !build.bus.chain.is_empty(),
                    track.mix.solo,
                    track.mix.mute,
                    !build.diagnostics.is_empty(),
                    track.devices.iter().any(|device| device.inner.is_some()),
                ];
                seen.iter_mut()
                    .zip(kinds)
                    .for_each(|(count, hit)| *count += usize::from(hit));
                if heard {
                    (end, tail) = (end.max(build.end), tail.max(build.tail));
                }
                if let Some(handle) = &build.live {
                    let newest = &compiled.live[&track.id.0];
                    for device in &track.devices {
                        let slot = |map: &ParamMap| map.slot(device.id.0, "gain_db");
                        assert_eq!(slot(&handle.map), slot(&newest.map), "seed {seed}");
                        for (bank, slot) in [
                            (&handle.bank, slot(&handle.map)),
                            (&newest.bank, slot(&newest.map)),
                        ] {
                            if let Some(slot) = slot {
                                bank.set(slot, 0.9);
                            }
                        }
                    }
                    live.push(track.id.0);
                    costs.insert(track.id.0, build.cost);
                }
                diagnostics.extend(build.diagnostics);
                buses.push(build.bus);
            }
            diagnostics.sort_by(subject_then_kind);
            assert_eq!(diagnostics, compiled.diagnostics, "seed {seed}");
            assert_eq!(live, compiled.live.keys().copied().collect::<Vec<_>>());
            assert_eq!(costs, compiled.costs, "seed {seed}");
            assert_eq!(end, compiled.content_end, "seed {seed}");
            assert_eq!(tail.min(10 * u64::from(RATE)), compiled.tail_frames);
            let beats = compiled.plan.beats().clone();
            let assembled = RenderPlan::empty().with_buses(RATE, buses).unwrap();
            let alone = render_offline(config_at(RATE), assembled.with_beats(beats), 4_000);
            let whole = render_offline(config_at(RATE), compiled.plan, 4_000).unwrap();
            assert_same_bits(&format!("seed {seed}"), &whole, &alone.unwrap());
            sounding += usize::from(whole.iter().any(|&sample| sample != 0.0));
            let untouched = compile(project, &store, &registry, RATE).unwrap().plan;
            let untouched = render_offline(config_at(RATE), untouched, 4_000).unwrap();
            audible += usize::from(bits(&untouched) != bits(&whole));
        }
    }
    assert!(sounding >= 8, "{sounding}");
    assert!(audible >= 4, "{audible}");
    assert!(seen.iter().all(|&count| count >= 4), "{seen:?}");
}

#[test]
fn the_calls_of_the_live_bus_keep_their_signatures() {
    type Compile = fn(
        &Project,
        &AssetStore,
        &ModuleRegistry,
        u32,
        TrackId,
        &mut Budget,
    ) -> Result<TrackBuild, CompileError>;
    let _: Compile = compile_track;
    let _: fn(u64) -> Budget = Budget::remaining;
    let _: fn(&mut Engine, u32, PlanBus) -> Result<(), EngineError> = Engine::swap_bus;
    let _: fn(&mut Engine, u64, [f32; 2]) -> Result<(), EngineError> = Engine::set_bus_target;
    let _: fn(&mut HostControl, u32, PlanBus) -> Result<(), EngineError> = HostControl::swap_bus;
    let _: fn(&mut HostControl, u64, [f32; 2]) -> Result<(), EngineError> =
        HostControl::set_bus_target;
}

#[test]
fn an_unknown_track_and_a_bad_rate_are_errors() {
    let studio = world(3, RATE);
    let (store, registry) = (store(&studio, RATE), ModuleRegistry::builtin());
    let one = |rate, track| {
        let mut budget = Budget::new();
        compile_track(&studio.project, &store, &registry, rate, track, &mut budget)
            .map(|build| build.bus.id)
    };
    let missing = TrackId(u64::MAX);
    assert_eq!(one(RATE, missing), Err(CompileError::UnknownTrack(missing)));
    assert_eq!(one(7_999, missing), Err(CompileError::Rate(7_999)));
    let first = studio.project.tracks()[0].id;
    assert_eq!(one(RATE, first), Ok(first.0));
    assert!(CompileError::UnknownTrack(missing)
        .to_string()
        .contains("track"));
}

#[test]
fn the_budget_of_one_call_is_what_the_other_buses_left() {
    let (studio, tracks, registry) = poly_budget_project();
    let [first, second, identity, oversized, third, gain] = tracks;
    let store = store(&studio, RATE);
    let build = |track: TrackId, budget: &mut Budget| {
        compile_track(&studio.project, &store, &registry, RATE, track, budget).unwrap()
    };
    let mut shared = Budget::new();
    let each: Vec<_> = tracks.iter().map(|&t| build(t, &mut shared)).collect();
    let on_graph: Vec<bool> = each.iter().map(|build| build.bus.graph.is_some()).collect();
    assert_eq!(on_graph, [true, true, false, false, false, true]);
    let (voice_cost, gain_cost) = (each[0].cost, each[5].cost);
    assert!(voice_cost > POLY_VOICES as u64 * u64::from(POLY_STATE));
    assert_eq!(each[1].cost, voice_cost);
    assert!(gain_cost > 0);
    let spent = 2 * voice_cost + gain_cost;
    assert_eq!(shared, Budget::remaining(spent));
    for (track, cost) in [(first, voice_cost), (second, voice_cost), (gain, gain_cost)] {
        let alone = build(track, &mut Budget::remaining(spent - cost));
        assert!(alone.bus.graph.is_some() && alone.live.is_some());
        assert_eq!(alone.cost, cost);
    }

    let mut remaining = Budget::remaining(2 * voice_cost);
    for (track, reason) in [
        (identity, None),
        (oversized, Some("bytes")),
        (third, Some("project")),
    ] {
        let skipped = build(track, &mut remaining);
        let diagnostics: Vec<_> = reason
            .into_iter()
            .map(|reason| {
                Diagnostic::new(
                    Subject::Track(track),
                    DiagnosticKind::Graph(GraphDiag::TooLarge(reason)),
                )
            })
            .collect();
        assert_eq!(skipped.diagnostics, diagnostics);
        assert!(skipped.bus.graph.is_none() && skipped.live.is_none());
        assert!(skipped.bus.chain.is_empty());
        assert_eq!(skipped.cost, 0);
        assert_eq!(remaining, Budget::remaining(2 * voice_cost));
    }
    assert_eq!(build(gain, &mut remaining).cost, gain_cost);
    assert_eq!(remaining, Budget::remaining(spent));
    assert_eq!(Budget::remaining(0), Budget::new());
    assert_eq!(
        Budget::remaining(u64::MAX),
        Budget::remaining(MAX_PLAN_BYTES)
    );
}

#[test]
fn asset_diagnostics_come_once_from_compile_and_from_each_track_alone() {
    let mut studio = Studio::new();
    let asset = studio.record("gone.wav", "ab".repeat(32), 2, RATE, 100);
    let tracks = [studio.track(), studio.track()];
    for track in tracks {
        studio.clip(track, asset, 0, 0, 50);
    }
    let store = studio.store(compile_common::BUDGET);
    let registry = ModuleRegistry::builtin();
    let about = |list: &[Diagnostic]| {
        let own = |d: &&Diagnostic| d.subject == Subject::Asset(asset);
        list.iter().filter(own).count()
    };
    let compiled = compile(&studio.project, &store, &registry, RATE).unwrap();
    assert_eq!(about(&compiled.diagnostics), 1);
    for track in tracks {
        let mut budget = Budget::new();
        let build =
            compile_track(&studio.project, &store, &registry, RATE, track, &mut budget).unwrap();
        assert_eq!(about(&build.diagnostics), 1);
        assert!(build.bus.clips.is_empty());
    }
}
