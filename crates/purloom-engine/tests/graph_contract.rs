use std::sync::Arc;

use purloom_devices::{Event, ModuleRegistry, WireError};
use purloom_engine::{
    BeatMap, BeatSegment, Built, FlatEnd, FlatGraph, FlatKey, FlatNode, FlatWire, GraphDiag,
    GraphPlan, GraphStats, LaneTable, LiveHandle, ParamBank, ParamMap, PlanPoint, RunAt,
    EVENT_CAP_GLOBAL, EVENT_CAP_VOICE, MAX_FAN_IN, MAX_PLAN_BYTES, MAX_PLAN_COST, MAX_PLAN_NODES,
    MAX_PLAN_WIRES, MAX_VOICES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT, ROOT_NOTES, STEAL_FADE_FRAMES,
};

fn assert_send<T: Send>() {}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn the_functions_of_sections_3_3_and_3_4_keep_their_signatures() {
    let _: fn(&FlatGraph, &ModuleRegistry, u32) -> Built = GraphPlan::build;
    let _: for<'a> fn(&mut GraphPlan, RunAt<'a>, &[Event], &mut [f32], &mut [f32]) = GraphPlan::run;
    let _: fn(&mut GraphPlan) = GraphPlan::release_all;
    let _: fn(&mut GraphPlan, &mut GraphPlan) = GraphPlan::adopt;
    let _: fn(&GraphPlan) -> u64 = GraphPlan::tail_frames;
    let _: fn(&GraphPlan) -> GraphStats = GraphPlan::stats;
    type SetLane = fn(&mut GraphPlan, u32, Option<Box<LaneTable>>) -> Option<Box<LaneTable>>;
    let _: SetLane = GraphPlan::set_lane;
    let _: fn(&ParamBank, u32, f32) = ParamBank::set;
    let _: fn(&ParamMap, u64, &str) -> Option<u32> = ParamMap::slot;
    let _: fn(Vec<BeatSegment>) -> BeatMap = BeatMap::new;
    let _: fn(&BeatMap, i64) -> f64 = BeatMap::at;
}

#[test]
fn the_data_types_of_section_3_3_and_3_4_have_these_fields() {
    let key = FlatKey {
        node: 1u64,
        key: String::new(),
    };
    let end = FlatEnd {
        node: Some(1u64),
        key: String::new(),
    };
    let wire = FlatWire {
        id: 1u64,
        from: end.clone(),
        to: end,
        amount: 1.0f32,
    };
    let kind = String::new();
    let node = FlatNode {
        id: 1u64,
        kind,
        version: 1u32,
        params: Vec::<(String, f64)>::new(),
    };
    let aliases = vec![(key.clone(), key)];
    let graph = FlatGraph {
        nodes: vec![node],
        wires: vec![wire],
        aliases,
    };
    let Built {
        plan: _,
        live: LiveHandle { map, bank },
        diagnostics,
    } = GraphPlan::build(&graph, &ModuleRegistry::new(), 48_000);
    let _: (ParamMap, Arc<ParamBank>, Vec<GraphDiag>) = (map, bank, diagnostics);
    let stats = GraphStats {
        sanitized: 0u64,
        resets: 0u64,
        dropped_events: 0u64,
        steals: 0u64,
        max_active_voices: 0u32,
        module_calls: 0u64,
    };
    assert_eq!(stats, GraphStats::default());
    let point = PlanPoint {
        frame: 0i64,
        value: 0.0f32,
        hold: false,
        curve: purloom_engine::PlanCurve::Linear,
    };
    let table = LaneTable {
        points: vec![point].into_boxed_slice(),
    };
    let segment = BeatSegment {
        frame: 0i64,
        beats: 0.0f64,
        per_frame: 0.0f64,
    };
    assert_eq!((table.points.len(), segment.frame), (1, 0));
}

fn exhaustive(diag: &GraphDiag) {
    match diag {
        GraphDiag::UnknownModule(_) | GraphDiag::Cycle(_) | GraphDiag::TooLarge(_) => {}
        GraphDiag::UnknownKey { .. } | GraphDiag::FanIn { .. } => {}
        GraphDiag::BadWire { .. } | GraphDiag::UnitMismatch { .. } => {}
        GraphDiag::VoiceIntoGlobal { .. } | GraphDiag::RegionConflict { .. } => {}
    }
}

#[test]
fn every_diagnostic_variant_keeps_its_payload() {
    let all = [
        GraphDiag::UnknownModule(1u64),
        GraphDiag::UnknownKey {
            node: 1u64,
            key: String::new(),
        },
        GraphDiag::BadWire {
            wire: 1u64,
            error: WireError::Domain,
        },
        GraphDiag::UnitMismatch { wire: 1u64 },
        GraphDiag::VoiceIntoGlobal { wire: 1u64 },
        GraphDiag::RegionConflict { node: 1u64 },
        GraphDiag::Cycle(vec![1u64]),
        GraphDiag::FanIn {
            node: 1u64,
            key: String::new(),
        },
        GraphDiag::TooLarge("nodes"),
    ];
    all.iter().for_each(exhaustive);
}

#[test]
fn the_limits_and_root_names_are_those_of_the_contract() {
    assert_eq!(
        (MAX_PLAN_NODES, MAX_PLAN_WIRES, MAX_FAN_IN, MAX_VOICES),
        (256, 1024, 32, 64)
    );
    assert_eq!((MAX_PLAN_COST, MAX_PLAN_BYTES), (2048, 256 << 20));
    assert_eq!(
        (EVENT_CAP_GLOBAL, EVENT_CAP_VOICE, STEAL_FADE_FRAMES),
        (512, 8, 64)
    );
    assert_eq!(
        (ROOT_AUDIO_IN, ROOT_NOTES, ROOT_AUDIO_OUT),
        ("audio_in", "notes", "audio_out")
    );
}

#[test]
fn the_plan_moves_to_the_audio_thread_and_the_bank_is_shared() {
    assert_send::<GraphPlan>();
    assert_send::<LiveHandle>();
    assert_send::<LaneTable>();
    assert_send_sync::<ParamBank>();
    assert_send_sync::<Arc<ParamBank>>();
}
