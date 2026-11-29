use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::sync::Arc;

use purloom_audio_io::{AssetStore, Pcm, DEFAULT_BUDGET_BYTES};
use purloom_core::{Command, History, ModuleKind, Project, SendSpec, SendTap, TrackId, TrackKind};
use purloom_devices::{
    Caps, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleRegistry, ModuleRuntime,
    ParameterId, ParameterSet, PortDesc, ScopeCap, Unit,
};
use purloom_engine::{
    compile_with_plugin_latencies, make_mock_descriptor, BypassPolicy, ControlResponse, Engine,
    EngineConfig, FaultReason, HostedPluginSlot, MockPluginBackend, ParamModEvent, PlanBus,
    PlanClip, PluginBusSpec, PluginEngineBridge, PluginError, PluginEvent, PluginFault,
    PluginFormat, PluginInstance, PluginStatus, RenderPlan, RestoreDisposition, Telemetry,
    WorkerFence, WorkerGeneration,
};

const RATE: u32 = 48_000;
const BLOCK: usize = 64;

fn sine_block(start_frame: usize, len: usize, freq_hz: f32, amp: f32) -> (Vec<f32>, Vec<f32>) {
    let mut left = Vec::with_capacity(len);
    let mut right = Vec::with_capacity(len);
    let w = 2.0 * PI * freq_hz / RATE as f32;
    for i in 0..len {
        let s = ((start_frame + i) as f32 * w).sin() * amp;
        left.push(s);
        right.push(s * 0.8);
    }
    (left, right)
}

fn max_sample_step(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0_f32, f32::max)
}

struct BadStatePlugin {
    latency: u32,
    gain: f32,
    fail_on_next: bool,
}

impl PluginInstance for BadStatePlugin {
    fn latency_frames(&self) -> u32 {
        self.latency
    }

    fn process(
        &mut self,
        audio_in: &[&[f32]],
        audio_out: &mut [&mut [f32]],
        _events: &[PluginEvent],
        _param_mods: &[ParamModEvent],
    ) -> Result<(), PluginError> {
        if self.fail_on_next {
            self.fail_on_next = false;
            return Err(PluginError::InvalidState {
                expected: "Processing",
                actual: "Deactivated".to_owned(),
            });
        }
        for (ch, out) in audio_out.iter_mut().enumerate() {
            for (dst, src) in out.iter_mut().zip(audio_in[ch].iter()) {
                *dst = *src * self.gain;
            }
        }
        Ok(())
    }

    fn save_opaque_state(&mut self) -> Result<Vec<u8>, PluginError> {
        Ok(self.gain.to_le_bytes().to_vec())
    }

    fn load_opaque_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        if bytes.len() != 4 {
            return Err(PluginError::StateLoadFailed("bad length".to_owned()));
        }
        self.gain = f32::from_le_bytes(bytes.try_into().unwrap());
        Ok(())
    }

    fn open_editor(
        &mut self,
        _parent: purloom_plugin_host::RawWindowHandle,
        _scale: f32,
    ) -> Result<(), PluginError> {
        Ok(())
    }

    fn close_editor(&mut self) {}
}

#[test]
fn plugin_lifecycle_audio_gain_and_pdc_propagation_into_delay_plan() {
    let mut backend = MockPluginBackend::new();
    let desc_a = make_mock_descriptor(101, "com.purloom.gain-a", PluginFormat::Clap, 128);
    let desc_ret = make_mock_descriptor(102, "com.purloom.reverb-ret", PluginFormat::Vst3, 256);
    let _ctrl_a = backend.register_plugin(desc_a.clone(), 0.5);
    let _ctrl_ret = backend.register_plugin(desc_ret.clone(), 0.75);

    let mut bridge = PluginEngineBridge::new(1, RATE, BLOCK as u32);
    bridge
        .insert_plugin(10, 1, &mut backend, desc_a.clone())
        .expect("instantiate plugin A");
    bridge
        .insert_plugin(20, 3, &mut backend, desc_ret.clone())
        .expect("instantiate return plugin");

    assert_eq!(bridge.bus_latency_samples(1), 128);
    assert_eq!(bridge.bus_latency_samples(2), 0);
    assert_eq!(bridge.bus_latency_samples(3), 256);

    // Build bus DAG: Bus 1 (L=128) -> Master (4) & Send -> Return (3, L=256) -> Master (4);
    // Bus 2 (L=0) -> Master (4).
    let buses = vec![
        PluginBusSpec::new(1).with_parent(4).with_sends(vec![3]),
        PluginBusSpec::new(2).with_parent(4),
        PluginBusSpec::new(3).with_parent(4),
        PluginBusSpec::new(4),
    ];
    let (delay_plan, summary) = bridge.solve_pdc(&buses);
    // Bus 1 -> Return (256) has path latency 128 + 256 = 384!
    assert_eq!(delay_plan.total_latency_frames, 384);
    assert_eq!(summary.total_latency_frames, 384);
    // Bus 1 direct edge to Master must compensate +256 to match Bus 1 -> Return (256).
    assert_eq!(delay_plan.buses[&1].intrinsic_latency_frames, 128);
    assert_eq!(delay_plan.buses[&1].edge_delay_frames, 256);
    assert_eq!(delay_plan.buses[&1].send_delays[0].delay_frames, 0);
    // Bus 2 (L=0) must compensate +384 to align with Bus 1 -> Return.
    assert_eq!(delay_plan.buses[&2].edge_delay_frames, 384);
    assert_eq!(summary.nodes[&10].intrinsic_latency_frames, 128);
    assert_eq!(summary.nodes[&20].intrinsic_latency_frames, 256);

    // Also verify live audio gain processing + live parameter update.
    let (mut l, mut r) = (vec![1.0_f32; BLOCK], vec![-0.5_f32; BLOCK]);
    let slot = bridge.slot_mut(10).unwrap();
    assert_eq!(slot.process_stereo(&mut l, &mut r), PluginStatus::Ready);
    assert!((l[0] - 0.5).abs() < 1e-6);
    assert!((r[0] + 0.25).abs() < 1e-6);

    assert!(bridge.set_param(10, 0, 0.25));
    let (mut l2, mut r2) = (vec![1.0_f32; BLOCK], vec![-0.5_f32; BLOCK]);
    assert_eq!(
        bridge
            .slot_mut(10)
            .unwrap()
            .process_stereo(&mut l2, &mut r2),
        PluginStatus::Ready
    );
    assert!((l2[0] - 0.25).abs() < 1e-6);
    assert!((r2[0] + 0.125).abs() < 1e-6);

    // Verify compile_with_plugin_latencies propagates plugin latencies into Project DelayPlan.
    let mut project = Project::new();
    let mut history = History::new();
    let master = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Master".to_owned(),
                    kind: TrackKind::Master,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let ret = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Return".to_owned(),
                    kind: TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let track_a = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Track A".to_owned(),
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let track_b = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Track B".to_owned(),
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: track_a,
                sends: vec![SendSpec {
                    target: ret,
                    gain: 1.0,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    let _ = master;

    let mut plugin_latencies = BTreeMap::new();
    plugin_latencies.insert(track_a.0, 128);
    plugin_latencies.insert(ret.0, 256);

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let compiled = compile_with_plugin_latencies(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &plugin_latencies,
    )
    .unwrap();
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, 384);
    assert_eq!(compiled.summary().total_latency_frames, 384);
    assert_eq!(
        compiled.plan.delay_plan().buses[&track_a.0].edge_delay_frames,
        256
    );
    assert_eq!(
        compiled.plan.delay_plan().buses[&track_b.0].edge_delay_frames,
        384
    );

    // Also run HostedPluginSlot directly inside Engine/Processor (activating DenormalGuard).
    let pcm = Arc::new(Pcm {
        channels: 2,
        frames: 256,
        samples: vec![0.8_f32; 512].into_boxed_slice(),
    });
    let clip = PlanClip {
        pcm,
        start: 0,
        pcm_start: 0,
        frames: 256,
        fade_in: 0,
        fade_out: 0,
        gain: 1.0,
        fade_in_curve: 0.0,
        fade_out_curve: 0.0,
        reverse: false,
        loop_frames: None,
        pitch_semitones: 0.0,
    };
    let effect = bridge.take_slot_as_effect(10).unwrap();
    let bus = PlanBus::new(1, vec![clip], vec![effect], [1.0, 1.0]).unwrap();
    let plan = RenderPlan::empty().with_buses(RATE, vec![bus]).unwrap();
    let (mut engine, mut proc) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![0.0_f32; 128];
    proc.process(&mut out);
    // Bus clip (0.8) * plugin gain (0.25 after live param update) = 0.2
    assert!(
        (out[0] - 0.2).abs() < 1e-5 && (out[1] - 0.2).abs() < 1e-5,
        "expected 0.2 from Processor with HostedPluginSlot, got ({}, {})",
        out[0],
        out[1]
    );
}

#[test]
fn stale_worker_generation_replies_are_dropped_without_corrupting_audio() {
    let mut backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(201, "com.purloom.fenced", PluginFormat::Clap, 64);
    let _ctrl = backend.register_plugin(desc.clone(), 0.5);

    let mut bridge = PluginEngineBridge::new(7, RATE, BLOCK as u32);
    bridge
        .insert_plugin(1, 10, &mut backend, desc)
        .expect("insert");
    let fence_gen1 = bridge.slot(1).unwrap().fence();
    assert_eq!(fence_gen1.worker_generation, WorkerGeneration::INITIAL);

    // Hot-reload bumps WorkerGeneration from 1 -> 2.
    let gen2 = bridge.hot_reload_slot(1, &mut backend).expect("hot reload");
    assert_eq!(gen2, WorkerGeneration(2));
    let fence_gen2 = bridge.slot(1).unwrap().fence();
    assert_eq!(fence_gen2.worker_generation, WorkerGeneration(2));

    let slot = bridge.slot_mut(1).unwrap();
    // Stale control reply from gen 1 must be dropped.
    assert!(slot
        .handle_control_reply(ControlResponse::Ack { fence: fence_gen1 })
        .is_none());
    assert_eq!(slot.stale_replies_dropped(), 1);

    // Stale audio reply from gen 1 must NOT overwrite active audio buffer.
    let stale_l = vec![99.0_f32; BLOCK];
    let stale_r = vec![-99.0_f32; BLOCK];
    let mut active_l = vec![0.25_f32; BLOCK];
    let mut active_r = vec![-0.25_f32; BLOCK];
    assert!(!slot.apply_worker_audio_reply(
        fence_gen1,
        &stale_l,
        &stale_r,
        &mut active_l,
        &mut active_r,
    ));
    assert_eq!(slot.stale_replies_dropped(), 2);
    assert!(active_l.iter().all(|&s| (s - 0.25).abs() < 1e-6));
    assert!(active_r.iter().all(|&s| (s + 0.25).abs() < 1e-6));

    // Wrong session or instance id also rejected.
    let wrong_session = WorkerFence {
        session_id: 999,
        ..fence_gen2
    };
    assert!(!slot.accept_reply(wrong_session));
    assert_eq!(slot.stale_replies_dropped(), 3);

    // Current gen 2 reply is accepted and writes audio cleanly.
    let fresh_l = vec![0.6_f32; BLOCK];
    let fresh_r = vec![-0.6_f32; BLOCK];
    assert!(slot.apply_worker_audio_reply(
        fence_gen2,
        &fresh_l,
        &fresh_r,
        &mut active_l,
        &mut active_r,
    ));
    assert!(active_l.iter().all(|&s| (s - 0.6).abs() < 1e-6));
    assert!(active_r.iter().all(|&s| (s + 0.6).abs() < 1e-6));
    assert!(slot
        .handle_control_reply(ControlResponse::Ack { fence: fence_gen2 })
        .is_some());
}

#[test]
fn timeout_bad_state_and_crash_auto_bypass_click_free_and_recover() {
    let telemetry = Arc::new(Telemetry::new());
    let mut backend = MockPluginBackend::new();
    let desc = make_mock_descriptor(301, "com.purloom.faulty", PluginFormat::Vst3, 0);
    let ctrl = backend.register_plugin(desc.clone(), 0.4);

    let mut bridge = PluginEngineBridge::new(42, RATE, BLOCK as u32)
        .with_crossfade_frames(64)
        .with_telemetry(Arc::clone(&telemetry));
    bridge
        .insert_plugin(1, 1, &mut backend, desc.clone())
        .expect("insert");
    // Save committed state so recovery restores exact gain.
    bridge
        .slot_mut(1)
        .unwrap()
        .save_opaque_state(1)
        .expect("save state");

    let mut rendered_l = Vec::new();
    let mut frame = 0usize;

    // 1. Warm up steady active processing (gain = 0.4).
    for _ in 0..4 {
        let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.8);
        assert_eq!(
            bridge.process_bus_stereo(1, &mut l, &mut r),
            PluginStatus::Ready
        );
        rendered_l.extend_from_slice(&l);
        frame += BLOCK;
    }

    // 2. Inject Timeout (AudioHang) via MockPluginControl -> click-free auto-bypass.
    ctrl.inject_fault(FaultReason::AudioHang);
    let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.8);
    let status = bridge.process_bus_stereo(1, &mut l, &mut r);
    assert_eq!(status, PluginStatus::Crashed);
    assert!(bridge.slot(1).unwrap().is_auto_bypassed());
    rendered_l.extend_from_slice(&l);
    frame += BLOCK;

    let events = bridge.drain_fault_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].fault, PluginFault::Timeout);
    assert!(events[0].auto_bypassed);
    assert_eq!(telemetry.plugin_faults(), 1);

    // Next block while bypassed passes clean dry input (gain 1.0, amplitude 0.8).
    let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.8);
    let dry_ref = l.clone();
    bridge.process_bus_stereo(1, &mut l, &mut r);
    for (out_s, dry_s) in l.iter().zip(dry_ref.iter()) {
        assert!(
            (out_s - dry_s).abs() < 1e-5,
            "expected clean pass-through bypass, got {out_s} vs {dry_s}"
        );
    }
    rendered_l.extend_from_slice(&l);
    frame += BLOCK;

    // Recover from Timeout -> bumps generation to 2, restores state, fades back to wet cleanly.
    let gen_before = bridge.slot(1).unwrap().generation();
    let outcomes = bridge
        .recover_slot(1, &mut backend)
        .expect("recover timeout");
    assert!(outcomes
        .iter()
        .any(|(_, d)| *d == RestoreDisposition::Applied));
    assert_eq!(bridge.slot(1).unwrap().generation(), gen_before.next());
    assert!(!bridge.slot(1).unwrap().is_auto_bypassed());

    for _ in 0..3 {
        let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.8);
        assert_eq!(
            bridge.process_bus_stereo(1, &mut l, &mut r),
            PluginStatus::Ready
        );
        rendered_l.extend_from_slice(&l);
        frame += BLOCK;
    }

    // 3. Inject Crashed (ProcessDied) -> click-free auto-bypass + recovery.
    ctrl.inject_fault(FaultReason::ProcessDied(Some(-11)));
    let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.8);
    assert_eq!(
        bridge.process_bus_stereo(1, &mut l, &mut r),
        PluginStatus::Crashed
    );
    rendered_l.extend_from_slice(&l);
    frame += BLOCK;

    let events = bridge.drain_fault_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].fault, PluginFault::Crashed);
    assert_eq!(telemetry.plugin_faults(), 2);

    bridge.recover_slot(1, &mut backend).expect("recover crash");
    assert_eq!(bridge.slot(1).unwrap().generation(), WorkerGeneration(3));
    for _ in 0..3 {
        let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.8);
        bridge.process_bus_stereo(1, &mut l, &mut r);
        rendered_l.extend_from_slice(&l);
        frame += BLOCK;
    }

    // 4. Test real BadState fault via custom PluginInstance returning InvalidState.
    let bad_desc = make_mock_descriptor(302, "com.purloom.badstate", PluginFormat::Clap, 0);
    let _ctrl_bad = backend.register_plugin(bad_desc.clone(), 0.4);
    let bad_slot = HostedPluginSlot::new(
        2,
        2,
        42,
        bad_desc,
        RATE,
        BLOCK as u32,
        Box::new(BadStatePlugin {
            latency: 0,
            gain: 0.4,
            fail_on_next: true,
        }),
    )
    .with_crossfade_frames(64)
    .with_telemetry(Arc::clone(&telemetry));
    bridge.attach_slot(bad_slot);

    let (mut bl, mut br) = sine_block(0, BLOCK, 220.0, 0.8);
    assert_eq!(
        bridge.process_bus_stereo(2, &mut bl, &mut br),
        PluginStatus::Bypassed
    );
    assert!(bridge.slot(2).unwrap().is_auto_bypassed());
    let bad_events = bridge.drain_fault_events();
    assert_eq!(bad_events.len(), 1);
    assert_eq!(bad_events[0].fault, PluginFault::BadState);
    assert_eq!(telemetry.plugin_faults(), 3);

    bridge
        .recover_slot(2, &mut backend)
        .expect("recover bad state");
    assert_eq!(bridge.slot(2).unwrap().generation(), WorkerGeneration(2));
    assert!(!bridge.slot(2).unwrap().is_auto_bypassed());

    // Verify bounded per-sample step across the ENTIRE multi-fault/recovery stream!
    let step = max_sample_step(&rendered_l);
    assert!(
        step < 0.08,
        "expected click-free fault auto-bypass & recovery, max_step={step}"
    );
}

#[test]
fn dynamic_latency_change_produces_bounded_click_free_transitions() {
    // Part 1: Dynamic latency changes through PluginEngineBridge (64 -> 192 -> 32 frames).
    let mut backend = MockPluginBackend::new();
    let desc_a = make_mock_descriptor(401, "com.purloom.dynlat", PluginFormat::Clap, 64);
    let _ctrl_a = backend.register_plugin(desc_a.clone(), 1.0);

    let mut bridge = PluginEngineBridge::new(9, RATE, BLOCK as u32).with_crossfade_frames(128);
    bridge
        .insert_plugin(1, 1, &mut backend, desc_a)
        .expect("insert");

    let buses = vec![
        PluginBusSpec::new(1).with_parent(3),
        PluginBusSpec::new(2).with_parent(3), // dry parallel bus compensated by PDC!
        PluginBusSpec::new(3),
    ];
    let (plan1, _) = bridge.solve_pdc(&buses);
    assert_eq!(plan1.total_latency_frames, 64);
    assert_eq!(plan1.buses[&2].edge_delay_frames, 64);

    let mut bus2_out = Vec::new();
    let mut frame = 0usize;

    // Warm up at delay = 64.
    for _ in 0..8 {
        let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.9);
        bridge.process_bus_stereo(2, &mut l, &mut r);
        bus2_out.extend_from_slice(&l);
        frame += BLOCK;
    }

    // Dynamic latency jump: 64 -> 192 frames mid-playback!
    let (plan2, summary2) = bridge.update_slot_latency(1, 192, &buses).unwrap();
    assert_eq!(plan2.total_latency_frames, 192);
    assert_eq!(summary2.total_latency_frames, 192);
    assert_eq!(plan2.buses[&2].edge_delay_frames, 192);

    for _ in 0..8 {
        let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.9);
        bridge.process_bus_stereo(2, &mut l, &mut r);
        bus2_out.extend_from_slice(&l);
        frame += BLOCK;
    }

    // Dynamic latency drop: 192 -> 32 frames mid-playback!
    let (plan3, summary3) = bridge.update_slot_latency(1, 32, &buses).unwrap();
    assert_eq!(plan3.total_latency_frames, 32);
    assert_eq!(summary3.total_latency_frames, 32);
    assert_eq!(plan3.buses[&2].edge_delay_frames, 32);

    for _ in 0..8 {
        let (mut l, mut r) = sine_block(frame, BLOCK, 220.0, 0.9);
        bridge.process_bus_stereo(2, &mut l, &mut r);
        bus2_out.extend_from_slice(&l);
        frame += BLOCK;
    }

    // Skip initial 64-frame fill-in warmup, check every transition sample step.
    let bridge_max_step = max_sample_step(&bus2_out[128..]);
    assert!(
        bridge_max_step < 0.08,
        "expected click-free dynamic PDC crossfade in bridge, max_step={bridge_max_step}"
    );

    // Part 2: Full Engine::swap dynamic PDC latency change via compile_with_plugin_latencies!
    struct ContinuousSine {
        phase: f64,
        step: f64,
    }
    impl ModuleRuntime for ContinuousSine {
        fn process(&mut self, io: &mut Io<'_>) {
            let [out_l, out_r] = io.stereo_out(0);
            for (l, r) in out_l.iter_mut().zip(out_r.iter_mut()) {
                let s = (self.phase.sin() * 0.8) as f32;
                *l = s;
                *r = s;
                self.phase += self.step;
            }
        }
        fn reset(&mut self) {
            self.phase = 0.0;
        }
        fn adopt(&mut self, previous: &mut dyn ModuleRuntime) -> bool {
            if let Some(prev) = previous.as_any_mut().downcast_mut::<Self>() {
                self.phase = prev.phase;
                true
            } else {
                false
            }
        }
    }

    let mut reg = ModuleRegistry::builtin();
    reg.register_module(ModuleDef {
        description: ModuleDescription::new(
            "test.cont_sine",
            1,
            vec![PortDesc {
                id: ParameterId::new("out").unwrap(),
                name: "out".into(),
                domain: Domain::Audio,
                dir: Dir::Out,
                unit: Unit::Unitless,
                channels: 2,
                fallback: false,
            }],
            ParameterSet::new(vec![]).unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: 0,
                cost: 1,
                state_bytes: 64,
            },
        )
        .unwrap(),
        build: |b| {
            Box::new(ContinuousSine {
                phase: 0.0,
                step: 2.0 * std::f64::consts::PI * 220.0 / f64::from(b.rate),
            })
        },
    })
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let _master = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Master".to_owned(),
                    kind: TrackKind::Master,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let track_plugin = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Plugin Track".to_owned(),
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let track_dry = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Dry Track".to_owned(),
                    kind: TrackKind::AudioOrInstrument,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: track_dry,
                position: 0,
                kind: ModuleKind::new("test.cont_sine").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let mut lat_64 = BTreeMap::new();
    lat_64.insert(track_plugin.0, 64);
    let compiled_64 = compile_with_plugin_latencies(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &lat_64,
    )
    .unwrap();
    assert_eq!(compiled_64.plan.delay_plan().total_latency_frames, 64);
    assert_eq!(
        compiled_64.plan.delay_plan().buses[&track_dry.0].edge_delay_frames,
        64
    );

    let mut lat_192 = BTreeMap::new();
    lat_192.insert(track_plugin.0, 192);
    let compiled_192 = compile_with_plugin_latencies(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &lat_192,
    )
    .unwrap();
    assert_eq!(compiled_192.plan.delay_plan().total_latency_frames, 192);
    assert_eq!(
        compiled_192.plan.delay_plan().buses[&track_dry.0].edge_delay_frames,
        192
    );

    let compiled_0 = compile_with_plugin_latencies(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &BTreeMap::new(),
    )
    .unwrap();
    assert_eq!(compiled_0.plan.delay_plan().total_latency_frames, 0);

    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), compiled_64.plan).unwrap();
    engine.play().unwrap();
    let mut rendered_left = Vec::new();
    let mut buf = vec![0.0_f32; 512];

    // Warm up at 64 frames PDC.
    for _ in 0..3 {
        processor.process(&mut buf);
        rendered_left.extend(buf.chunks_exact(2).map(|f| f[0]));
    }
    // Live swap 64 -> 192 frames PDC!
    engine.swap_plan(compiled_192.plan).unwrap();
    for _ in 0..4 {
        processor.process(&mut buf);
        rendered_left.extend(buf.chunks_exact(2).map(|f| f[0]));
    }
    // Live swap 192 -> 0 frames PDC!
    engine.swap_plan(compiled_0.plan).unwrap();
    for _ in 0..4 {
        processor.process(&mut buf);
        rendered_left.extend(buf.chunks_exact(2).map(|f| f[0]));
    }

    let swap_max_step = max_sample_step(&rendered_left[128..]);
    assert!(
        swap_max_step < 0.08,
        "expected click-free Engine::swap dynamic PDC crossfade, max_step={swap_max_step}"
    );
}

#[test]
fn worker_supervisor_backend_runs_real_subprocess_with_fault_bypass_and_recovery() {
    use purloom_engine::{
        PluginDescriptor, PluginId, SupervisorConfig, WorkerPluginSpec, WorkerSupervisorBackend,
    };
    use std::time::Duration;

    let worker_bin = purloom_engine::resolve_worker_binary(None);
    if worker_bin.is_err() {
        // Build might not have produced worker binary in isolated library-only unit runs; skip gracefully?
        // Actually cargo builds bin targets alongside test when present, or fail loudly if missing:
        panic!(
            "purloom-plugin-worker binary not found: {:?}",
            worker_bin.err()
        );
    }

    let mut cfg = SupervisorConfig::default().with_process_timeout(Duration::from_millis(80));
    cfg.worker_binary = Some(worker_bin.unwrap());

    let mut backend = WorkerSupervisorBackend::new(cfg)
        .with_spec_override("test.worker.gain", WorkerPluginSpec::Gain(0.5))
        .with_spec_override("test.worker.crash", WorkerPluginSpec::CrashOnBlock(1));

    let gain_desc = PluginDescriptor {
        id: PluginId(101),
        stable_id: "test.worker.gain".to_owned(),
        name: "WorkerGain".to_owned(),
        vendor: "PurloomTest".to_owned(),
        version: "1.0.0".to_owned(),
        format: PluginFormat::Clap,
        path: std::path::PathBuf::from("worker-gain.clap"),
        audio_inputs: 2,
        audio_outputs: 2,
        supports_note_input: false,
        supports_param_mod: false,
        has_gui: false,
        default_latency_frames: 0,
    };

    let mut bridge = PluginEngineBridge::new(42, RATE, BLOCK as u32);
    bridge.insert_plugin(1, 1, &mut backend, gain_desc).unwrap();
    let mut slot = bridge.remove_plugin(1).unwrap();

    // Feed audio blocks through lock-free SPSC bridge to real purloom-plugin-worker OS subprocess.
    let mut saw_attenuated = false;
    for b in 0..40 {
        let mut left = vec![0.8_f32; BLOCK];
        let mut right = vec![0.4_f32; BLOCK];
        let status = slot.process_stereo(&mut left, &mut right);
        assert_eq!(status, PluginStatus::Ready);
        if b > 0 && (left[0] - 0.4).abs() < 0.05 && (right[0] - 0.2).abs() < 0.05 {
            saw_attenuated = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        saw_attenuated,
        "expected attenuated audio from real purloom-plugin-worker subprocess"
    );

    // CrashOnBlock(1) must transition cleanly to auto-bypass on RT without blocking, then recover.
    let crash_desc = PluginDescriptor {
        id: PluginId(102),
        stable_id: "test.worker.crash".to_owned(),
        name: "WorkerCrash".to_owned(),
        vendor: "PurloomTest".to_owned(),
        version: "1.0.0".to_owned(),
        format: PluginFormat::Clap,
        path: std::path::PathBuf::from("worker-crash.clap"),
        audio_inputs: 2,
        audio_outputs: 2,
        supports_note_input: false,
        supports_param_mod: false,
        has_gui: false,
        default_latency_frames: 0,
    };
    let mut crash_slot =
        HostedPluginSlot::instantiate(2, 1, 42, &mut backend, crash_desc, RATE, BLOCK as u32)
            .unwrap();
    let mut faulted = false;
    for _ in 0..50 {
        let mut left = vec![0.5_f32; BLOCK];
        let mut right = vec![0.5_f32; BLOCK];
        let status = crash_slot.process_stereo(&mut left, &mut right);
        if status == PluginStatus::Crashed {
            faulted = true;
            assert!(crash_slot.is_auto_bypassed());
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        faulted,
        "expected crashed worker subprocess to trigger auto-bypass"
    );

    backend.set_spec_override("test.worker.crash", WorkerPluginSpec::Gain(0.25));
    crash_slot.recover(&mut backend).unwrap();
    assert_eq!(crash_slot.status(), PluginStatus::Ready);
    assert_eq!(crash_slot.fence().worker_generation, WorkerGeneration(2));
}
