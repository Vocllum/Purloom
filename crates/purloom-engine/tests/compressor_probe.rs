mod alloc_common;
mod compile_common;

use std::sync::Arc;

use alloc_common::heap_events_during;
use compile_common::{bits, Studio, BUDGET};
use purloom_core::{Command, DeviceId, ModuleKind, ParamKey, TrackId, TrackIoRoute, SUITE_KIND};
use purloom_engine::{
    compile_live, compile_track, factory_def, host_pair, Budget, DeviceFormat, DspProbeConsumer,
    DspProbePacket, Engine, EngineConfig, ManualClock, ModuleRegistry, Pump, PumpConfig,
};

const RATE: u32 = 48_000;
const KIND: &str = "purloom.compressor";
fn settings(threshold: f64) -> [(&'static str, f64); 5] {
    [
        ("threshold_db", threshold),
        ("ratio", 1.0),
        ("attack_ms", 0.0),
        ("release_ms", 0.0),
        ("knee_db", 0.0),
    ]
}

fn measure(
    pump: &mut Pump,
    rx: &mut DspProbeConsumer,
    track: TrackId,
) -> (Vec<(u16, i32)>, Vec<u32>) {
    let mut out = [0.0_f32; 514];
    assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
    assert_eq!(rx.dropped(), 0);
    let mut samples = Vec::new();
    rx.drain_all(|pkt| {
        if let DspProbePacket::CompressorGrSample {
            track_id,
            device_idx,
            gr_db,
            ..
        } = pkt
        {
            assert_eq!(track_id, track.0);
            assert!(gr_db.is_finite());
            samples.push((device_idx, (100.0 * gr_db).round() as i32));
        }
    });
    (samples, bits(&out))
}

fn repeated(registry: ModuleRegistry, sidechain: bool) {
    let mut studio = Studio::new();
    let track = studio.track();
    let source = studio.track();
    let asset = studio.float("tone.wav", &[0.5; 8192], 2, RATE);
    studio.clip(if sidechain { source } else { track }, asset, 0, 0, 4096);
    if sidechain {
        studio.run(Command::SetTrackIo {
            id: track,
            io: TrackIoRoute {
                sidechain_source: Some(source),
                ..Default::default()
            },
        });
    }
    studio.device(track, KIND, 99, true, &[]);
    studio.device(track, KIND, 1, false, &[]);
    studio.device(track, KIND, 1, true, &settings(0.5));
    studio.device(track, "purloom.gain", 1, true, &[]);
    studio.device(track, KIND, 1, true, &settings(0.2));
    let mut store = studio.store(BUDGET);
    let mut plan = || {
        compile_live(&studio.project, &mut store, &registry, RATE)
            .unwrap()
            .plan
    };
    let config = EngineConfig {
        scratch_frames: 63,
        ..EngineConfig::new(RATE).with_dag_workers(2)
    };
    let (mut control, mut pump) = host_pair(
        config,
        PumpConfig::new(DeviceFormat::F32, 2),
        plan(),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut rx = control.take_dsp_probe_consumer().unwrap();
    let (mut engine, mut plain) = Engine::new(config, plan()).unwrap();
    control.play().unwrap();
    engine.play().unwrap();
    pump.render(&mut [0.0_f32; 6144]);
    plain.process(&mut [0.0_f32; 6144]);
    let devices = &studio.project.track(track).unwrap().devices;
    let mut bound = 0;
    rx.drain_all_with_device(|packet, id| {
        if let DspProbePacket::CompressorGrSample { device_idx, .. } = packet {
            assert_eq!(id, Some(devices[usize::from(device_idx)].id.0));
            bound += 1;
        }
    });
    assert!(bound >= 2);
    let mut expected = [0.0_f32; 514];
    plain.process(&mut expected);
    assert!(expected.iter().any(|&s| s != 0.0));
    let (samples, pcm) = measure(&mut pump, &mut rx, track);
    assert_eq!(pcm, bits(&expected));
    let input = 20.0 * 0.5_f64.log10();
    let first = (input + 30.0) * 0.95;
    let second_input = if sidechain { input } else { input - first };
    let second = (second_input + 48.0) * 0.95;
    assert_eq!(
        samples,
        [
            (2, (100.0 * first).round() as i32),
            (4, (100.0 * second).round() as i32)
        ]
    );
}

#[test]
fn graph_probes_skip_unknown_and_bypassed_devices() {
    repeated(ModuleRegistry::builtin(), false);
}

#[test]
fn sidechain_probes_use_the_detector_of_each_compressor() {
    repeated(ModuleRegistry::builtin(), true);
}

#[test]
fn chain_probes_keep_original_slots_after_compaction() {
    let builtin = ModuleRegistry::builtin();
    let mut legacy = ModuleRegistry::new();
    for kind in [KIND, "purloom.gain"] {
        legacy
            .register(builtin.get(kind, 1).unwrap().clone())
            .unwrap();
    }
    repeated(legacy.clone(), false);
    repeated(legacy, true);
}

fn factory(studio: &mut Studio, track: TrackId, params: &[(&str, f64)]) -> DeviceId {
    let id = DeviceId(studio.project.next_id());
    let def = factory_def(KIND, 1).unwrap().unwrap();
    studio.run(Command::AddSuiteDevice {
        track,
        position: studio.project.track(track).unwrap().devices.len(),
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: def.suite_version,
        params: Default::default(),
        inner: def.suite,
    });
    for &(key, value) in params {
        studio.run(Command::SetDeviceParam {
            id,
            key: ParamKey::new(key).unwrap(),
            value,
        });
    }
    id
}

#[test]
fn factory_probes_follow_live_reorder_and_bypass_on_the_first_callback() {
    let mut studio = Studio::new();
    let track = studio.track();
    let asset = studio.float("tone.wav", &[0.5; 8192], 2, RATE);
    studio.clip(track, asset, 0, 0, 4096);
    let strong = factory(&mut studio, track, &settings(0.5));
    studio.device(track, "purloom.gain", 1, true, &[]);
    let unity = factory(&mut studio, track, &[("ratio", 0.0)]);
    let registry = ModuleRegistry::builtin();
    let mut store = studio.store(BUDGET);
    let compiled = compile_live(&studio.project, &mut store, &registry, RATE).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig::new(DeviceFormat::F32, 2),
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut rx = control.take_dsp_probe_consumer().unwrap();
    control.play().unwrap();
    pump.render(&mut [0.0_f32; 2048]);
    rx.drain_all(|_| {});
    let mut edit = |command| {
        studio.run(command);
        let built = compile_track(
            &studio.project,
            &store,
            &registry,
            RATE,
            track,
            &mut Budget::new(),
        )
        .unwrap();
        assert!(built.diagnostics.is_empty());
        control.swap_bus(RATE, built.bus).unwrap();
        let (samples, _) = measure(&mut pump, &mut rx, track);
        assert_eq!(control.poll().collected, 1);
        samples
    };
    assert_eq!(
        edit(Command::MoveDevice {
            id: unity,
            track,
            position: 0
        }),
        [(0, 0), (1, 2278)]
    );
    assert_eq!(
        edit(Command::SetDeviceEnabled {
            id: strong,
            enabled: false
        }),
        [(0, 0)]
    );
    assert!(edit(Command::SetDeviceEnabled {
        id: unity,
        enabled: false
    })
    .is_empty());
    assert_eq!(
        edit(Command::SetDeviceEnabled {
            id: strong,
            enabled: true
        }),
        [(1, 2278)]
    );
}

#[test]
fn same_slot_packets_from_two_live_plans_keep_their_original_device_ids() {
    let mut studio = Studio::new();
    let track = studio.track();
    let asset = studio.float("tone.wav", &[0.5; 8192], 2, RATE);
    studio.clip(track, asset, 0, 0, 4096);
    let old = factory(&mut studio, track, &settings(0.5));
    let registry = ModuleRegistry::builtin();
    let mut store = studio.store(BUDGET);
    let mut plan = |studio: &Studio| {
        compile_live(&studio.project, &mut store, &registry, RATE)
            .unwrap()
            .plan
    };
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig::new(DeviceFormat::F32, 2),
        plan(&studio),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut rx = control.take_dsp_probe_consumer().unwrap();
    control.play().unwrap();
    pump.render(&mut [0.0_f32; 2048]);
    rx.drain_all(|_| {});
    let mut out = [0.0_f32; 514];
    assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
    studio.run(Command::RemoveDevice { id: old });
    let new = studio.device(track, KIND, 1, true, &[("ratio", 0.0)]);
    assert_ne!(old, new);
    control.swap_plan(plan(&studio)).unwrap();
    assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
    let mut readings = Vec::new();
    rx.drain_all_with_device(|packet, device| match packet {
        DspProbePacket::CompressorGrSample {
            track_id,
            device_idx,
            gr_db,
            ..
        } => {
            assert_eq!((track_id, device_idx), (track.0, 0));
            readings.push((device, (gr_db * 100.0).round() as i32));
        }
        _ => assert_eq!(device, None),
    });
    assert_eq!(rx.dropped(), 0);
    assert_eq!(readings, [(Some(old.0), 2278), (Some(new.0), 0)]);
}

#[test]
fn unbound_probes_preserve_capacity_and_drain_snapshots() {
    let (mut tx, mut rx) = purloom_engine::DspProbeRing::new(2);
    let packet = DspProbePacket::CompressorGrSample {
        track_id: 1,
        device_idx: 0,
        gr_db: 3.0,
        input_db: 0.0,
    };
    assert!(tx.push_compressor_gr(1, 0, 3.0, 0.0));
    let drained = rx.drain_all_with_device(|seen, id| {
        assert_eq!((seen, id), (packet, None));
        assert!(tx.try_push(packet).is_ok());
    });
    assert_eq!((drained, rx.len(), tx.available_slots()), (1, 1, 1));
    assert!(tx.try_push(packet).is_ok());
    assert_eq!(tx.try_push(packet), Err(packet));
    assert_eq!(
        rx.drain_with_device(1, |seen, id| assert_eq!((seen, id), (packet, None))),
        1
    );
    assert_eq!(rx.pop(), Some(packet));
    assert_eq!((rx.pushed(), rx.dropped()), (3, 1));
}

#[test]
fn live_graph_budget_includes_only_bound_compressor_taps() {
    use purloom_engine::{DiagnosticKind, GraphDiag, MAX_PLAN_BYTES};

    let mut studio = Studio::new();
    let reference = studio.track();
    let measured = studio.track();
    let single = studio.track();
    let mut registry = ModuleRegistry::builtin();
    // Keep node storage identical and vary only the binding to compressor telemetry.
    let mut other = registry.module(KIND, 1).unwrap().clone();
    other.description.kind = "test.limiter";
    registry.register_module(other).unwrap();
    studio.device(reference, "test.limiter", 1, true, &[]);
    studio.device(measured, KIND, 1, true, &[]);
    studio.device(measured, KIND, 1, false, &[]);
    studio.device(single, KIND, 1, true, &[]);
    let mut store = studio.store(BUDGET);
    let compiled = compile_live(&studio.project, &mut store, &registry, RATE).unwrap();
    let plain = compiled.costs[&reference.0];
    let with_tap = compiled.costs[&measured.0];
    assert_eq!(with_tap, compiled.costs[&single.0]);
    assert!(with_tap > plain, "probe={with_tap}, unbound={plain}");

    let build = |track, budget: &mut Budget| {
        compile_track(&studio.project, &store, &registry, RATE, track, budget).unwrap()
    };
    let mut short = Budget::remaining(MAX_PLAN_BYTES - with_tap + 1);
    let unchanged = short.clone();
    let bypassed = build(measured, &mut short);
    assert_eq!(bypassed.cost, 0);
    assert!(bypassed.live.is_none());
    assert!(bypassed.diagnostics.iter().any(|diag| matches!(
        diag.kind,
        DiagnosticKind::Graph(GraphDiag::TooLarge("project"))
    )));
    assert_eq!(short, unchanged);
    assert_eq!(build(reference, &mut short).cost, plain);
    let mut exact = Budget::remaining(MAX_PLAN_BYTES - with_tap);
    assert_eq!(build(measured, &mut exact).cost, with_tap);
    assert_eq!(exact, Budget::remaining(MAX_PLAN_BYTES));
}

fn acknowledged_gr_for_same_id(bypass_pulse: bool) {
    let mut studio = Studio::new();
    let track = studio.track();
    let asset = studio.float("old-graph.wav", &[0.5; 8192], 2, RATE);
    studio.clip(track, asset, 0, 0, 4096);
    let id = studio.device(track, KIND, 1, true, &settings(0.5));
    let registry = ModuleRegistry::builtin();
    let mut store = studio.store(BUDGET);
    let mut plan = |studio: &Studio| {
        compile_live(&studio.project, &mut store, &registry, RATE)
            .unwrap()
            .plan
    };
    let (mut host, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig::new(DeviceFormat::F32, 2),
        plan(&studio),
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    let mut rx = host.take_dsp_probe_consumer().unwrap();
    host.play().unwrap();
    pump.render(&mut [0.0; 2048]);
    rx.drain_all(|_| {});
    let edit_watermark = rx.len();
    assert_eq!(edit_watermark, 0);

    let target = if bypass_pulse {
        studio.run(Command::SetDeviceEnabled { id, enabled: false });
        id
    } else {
        studio.run(purloom_engine::plan_expand(&studio.project, id, &registry).unwrap());
        studio
            .project
            .device(id)
            .unwrap()
            .inner
            .as_ref()
            .unwrap()
            .nodes[0]
            .id
    };
    assert_eq!(target == id, bypass_pulse);
    let mut out = [0.0; 512];
    assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);

    if bypass_pulse {
        host.swap_plan(plan(&studio)).unwrap();
        studio.run(Command::SetDeviceEnabled { id, enabled: true });
    }
    studio.run(Command::SetDeviceParam {
        id: target,
        key: ParamKey::new("ratio").unwrap(),
        value: 0.0,
    });
    host.swap_plan(plan(&studio)).unwrap();
    assert_eq!(host.poll().collected, 0);
    assert_eq!(host.plans_in_flight(), if bypass_pulse { 2 } else { 1 });
    assert!(rx.len() > edit_watermark);
    if bypass_pulse {
        assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
        assert_eq!(host.poll().collected, 1);
        assert_eq!(host.plans_in_flight(), 1);
    }
    assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
    assert_eq!(host.poll().collected, 1);
    assert_eq!(host.plans_in_flight(), 0);

    let acknowledged_watermark = rx.len();
    let mut before_ack = [(0u64, 0u16, None, 0i32); 8];
    let mut count = 0;
    let drains = heap_events_during(|| {
        assert_eq!(
            rx.drain_with_device(acknowledged_watermark, |packet, did| {
                if let DspProbePacket::CompressorGrSample {
                    track_id,
                    device_idx,
                    gr_db,
                    ..
                } = packet
                {
                    before_ack[count] = (track_id, device_idx, did, (gr_db * 100.).round() as i32);
                    count += 1;
                }
            }),
            acknowledged_watermark
        );
    });
    assert_eq!(drains, 0);
    assert_eq!(
        &before_ack[..count],
        &[(track.0, 0, Some(id.0), 2278), (track.0, 0, Some(id.0), 0)]
    );
    eprintln!("same outer ID {:?}, edit watermark {edit_watermark}, applied watermark {acknowledged_watermark}, queued GR {:?}",id,&before_ack[..count]);
    assert_eq!(heap_events_during(|| pump.render(&mut out)), 0);
    let mut observed = None;
    assert_eq!(
        heap_events_during(|| {
            rx.drain_all_with_device(|packet, did| {
                if let DspProbePacket::CompressorGrSample {
                    track_id,
                    device_idx,
                    gr_db,
                    ..
                } = packet
                {
                    assert_eq!((track_id, device_idx, did), (track.0, 0, Some(id.0)));
                    assert!(observed.replace(gr_db).is_none());
                }
            });
        }),
        0
    );
    assert_eq!(observed, Some(0.));
    assert_eq!(rx.dropped(), 0);
}

#[test]
fn fifo_boundary_follows_actual_ack_of_same_id_leaf_replacement() {
    acknowledged_gr_for_same_id(false);
}

#[test]
fn fifo_boundary_waits_for_both_callbacks_when_same_id_is_bypassed_then_reenabled() {
    acknowledged_gr_for_same_id(true);
}
