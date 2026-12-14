mod graph_common;

use std::collections::BTreeMap;

use graph_common::{flat, node, silence, wire, Host, RATE, ROOT};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{
    Command, DeviceId, History, ModuleKind, Project, SendSpec, SendTap, TrackId, TrackKind,
};
use purloom_devices::{
    Build, Caps, Curve, Dir, Domain, Io, ModuleDef, ModuleDescription, ModuleRegistry,
    ModuleRuntime, ParameterDefinition, ParameterId, ParameterSet, ParameterSpec, PortDesc,
    ScopeCap, Unit,
};
use purloom_engine::{
    compile, compile_with_policy, render_offline, BypassPolicy, EngineConfig, FlatGraph, GraphDiag,
    GraphPlan, MAX_PDC_FRAMES, ROOT_AUDIO_IN, ROOT_AUDIO_OUT,
};

struct FixedLatencyDelay {
    delay: usize,
    pos: usize,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
}

impl FixedLatencyDelay {
    fn new(delay: usize) -> Self {
        let len = delay.max(1);
        Self {
            delay,
            pos: 0,
            buf_l: vec![0.0; len],
            buf_r: vec![0.0; len],
        }
    }
}

impl ModuleRuntime for FixedLatencyDelay {
    fn process(&mut self, io: &mut Io<'_>) {
        let frames = io.frames();
        if self.delay == 0 {
            for ch in 0..2 {
                let input = io.audio_in(0, ch);
                let out = io.audio_out(1, ch);
                for (o, i) in out.iter_mut().zip(input.iter()) {
                    *o = *i;
                }
            }
            return;
        }
        let in_l = io.audio_in(0, 0);
        let in_r = io.audio_in(0, 1);
        let [out_l, out_r] = io.stereo_out(1);
        for i in 0..frames {
            let xl = in_l.get(i).copied().unwrap_or(0.0);
            let xr = in_r.get(i).copied().unwrap_or(xl);
            let dl = self.buf_l[self.pos];
            let dr = self.buf_r[self.pos];
            self.buf_l[self.pos] = xl;
            self.buf_r[self.pos] = xr;
            self.pos = (self.pos + 1) % self.delay;
            if let Some(o) = out_l.get_mut(i) {
                *o = dl;
            }
            if let Some(o) = out_r.get_mut(i) {
                *o = dr;
            }
        }
    }

    fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.pos = 0;
    }

    fn latency_samples(&self) -> u32 {
        self.delay as u32
    }
}

struct ImpulseGen {
    sent: bool,
    amp: f32,
}

impl ModuleRuntime for ImpulseGen {
    fn process(&mut self, io: &mut Io<'_>) {
        let [out_l, out_r] = io.stereo_out(0);
        out_l.fill(0.0);
        out_r.fill(0.0);
        if !self.sent && !out_l.is_empty() {
            out_l[0] = self.amp;
            out_r[0] = self.amp;
            self.sent = true;
        }
    }

    fn reset(&mut self) {
        self.sent = false;
    }
}

struct InvertPass;

impl ModuleRuntime for InvertPass {
    fn process(&mut self, io: &mut Io<'_>) {
        for ch in 0..2 {
            let input = io.audio_in(0, ch);
            for (o, x) in io.audio_out(1, ch).iter_mut().zip(input) {
                *o = -*x;
            }
        }
    }

    fn reset(&mut self) {}
}

struct ConstHalfGen;

impl ModuleRuntime for ConstHalfGen {
    fn process(&mut self, io: &mut Io<'_>) {
        let [out_l, out_r] = io.stereo_out(0);
        out_l.fill(0.5);
        out_r.fill(0.5);
    }

    fn reset(&mut self) {}
}

fn audio_port(id: &str, dir: Dir, channels: u8) -> PortDesc {
    PortDesc {
        id: ParameterId::new(id).unwrap(),
        name: id.into(),
        domain: Domain::Audio,
        dir,
        unit: Unit::Unitless,
        channels,
        fallback: false,
    }
}

fn latency_def(
    kind: &'static str,
    latency_frames: u32,
    build: fn(&Build<'_>) -> Box<dyn ModuleRuntime>,
) -> ModuleDef {
    let ports = vec![audio_port("in", Dir::In, 2), audio_port("out", Dir::Out, 2)];
    let caps = Caps {
        scope: ScopeCap::Global,
        latency_frames,
        cost: 1,
        state_bytes: 1024,
    };
    let description =
        ModuleDescription::new(kind, 1, ports, ParameterSet::new(vec![]).unwrap(), caps).unwrap();
    ModuleDef { description, build }
}

fn pdc_registry() -> ModuleRegistry {
    let mut reg = ModuleRegistry::builtin();
    reg.register_module(latency_def("test.lat64", 64, |_| {
        Box::new(FixedLatencyDelay::new(64))
    }))
    .unwrap();
    reg.register_module(latency_def("test.lat128", 128, |_| {
        Box::new(FixedLatencyDelay::new(128))
    }))
    .unwrap();
    reg.register_module(latency_def("test.lat256", 256, |_| {
        Box::new(FixedLatencyDelay::new(256))
    }))
    .unwrap();
    reg.register_module(latency_def("test.lat4096", 4096, |_| {
        Box::new(FixedLatencyDelay::new(4096))
    }))
    .unwrap();
    reg.register_module(latency_def("test.lat_over", MAX_PDC_FRAMES + 1, |_| {
        Box::new(FixedLatencyDelay::new(0))
    }))
    .unwrap();
    reg.register_module(latency_def("test.invert", 0, |_| Box::new(InvertPass)))
        .unwrap();
    reg.register_module(ModuleDef {
        description: ModuleDescription::new(
            "test.const_half",
            1,
            vec![audio_port("out", Dir::Out, 2)],
            ParameterSet::new(vec![]).unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: 0,
                cost: 1,
                state_bytes: 0,
            },
        )
        .unwrap(),
        build: |_| Box::new(ConstHalfGen),
    })
    .unwrap();
    reg.register_module(ModuleDef {
        description: ModuleDescription::new(
            "test.impulse",
            1,
            vec![audio_port("out", Dir::Out, 2)],
            ParameterSet::new(vec![ParameterDefinition::new(
                ParameterId::new("amp").unwrap(),
                "Amp",
                Unit::Unitless,
                ParameterSpec::new(-2.0, 2.0, 1.0, Curve::Linear, true).unwrap(),
            )
            .unwrap()])
            .unwrap(),
            Caps {
                scope: ScopeCap::Global,
                latency_frames: 0,
                cost: 1,
                state_bytes: 64,
            },
        )
        .unwrap(),
        build: |b| {
            Box::new(ImpulseGen {
                sent: false,
                amp: b.values.first().copied().unwrap_or(1.0),
            })
        },
    })
    .unwrap();
    reg
}

#[test]
fn intra_graph_parallel_branch_pdc_cancels_dry_and_delayed_branches() {
    let reg = pdc_registry();
    // ROOT_AUDIO_IN -> lat128 -> ROOT_AUDIO_OUT
    // ROOT_AUDIO_IN -> invert -> ROOT_AUDIO_OUT
    let graph: FlatGraph = flat(
        vec![node(1, "test.lat128"), node(2, "test.invert")],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(3, (ROOT, ROOT_AUDIO_IN), (Some(2), "in"), 1.0),
            wire(4, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &reg, RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    assert_eq!(built.plan.latency_samples(), 128);
    assert_eq!(built.plan.summary().total_latency_frames, 128);

    let mut input = vec![[0.0_f32; 2]; 512];
    for (i, frame) in input.iter_mut().enumerate() {
        let s = ((i as f32) * 0.13).sin();
        *frame = [s, s * 0.5];
    }
    let out = Host::new(built.plan, RATE).render(&input, &[], &[64, 100, 348]);
    for (i, frame) in out.iter().enumerate().skip(128) {
        assert!(
            frame[0].abs() < 1e-6 && frame[1].abs() < 1e-6,
            "frame {i} did not cancel: {frame:?}"
        );
    }
}

#[test]
fn intra_graph_fan_in_two_roots_aligns_without_double_compensation() {
    let reg = pdc_registry();
    // Root 1 (id 1): impulse(1.0) -> lat64 -> ROOT_AUDIO_OUT AND impulse(1.0) -> invert -> ROOT_AUDIO_OUT (cancels!)
    // Root 2 (id 4): impulse(0.5) -> ROOT_AUDIO_OUT (aligned by +64 frames, outputting 0.5 at frame 64)
    let mut gen2 = node(4, "test.impulse");
    gen2.params.push(("amp".to_owned(), 0.625)); // normalized 0.625 in [-2, 2] => +0.5
    let graph = flat(
        vec![
            node(1, "test.impulse"),
            node(2, "test.lat64"),
            node(3, "test.invert"),
            gen2,
        ],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(3, (Some(1), "out"), (Some(3), "in"), 1.0),
            wire(4, (Some(3), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            wire(5, (Some(4), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &reg, RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    assert_eq!(built.plan.latency_samples(), 64);

    let out = Host::new(built.plan, RATE).render(&silence(160), &[], &[160]);
    for (i, frame) in out.iter().enumerate() {
        if i == 64 {
            assert!(
                (frame[0] - 0.5).abs() < 1e-6,
                "expected 0.5 at aligned frame 64, got {frame:?}"
            );
        } else {
            assert!(
                frame[0].abs() < 1e-6,
                "unexpected energy at frame {i}: {frame:?}"
            );
        }
    }
}

#[test]
fn disconnected_orphan_and_unrouted_return_do_not_inflate_pdc() {
    let reg = pdc_registry();
    // 1. Disconnected high-latency node in GraphPlan
    let graph = flat(
        vec![node(1, "test.lat4096"), node(2, "test.invert")],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(2), "in"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &reg, RATE);
    assert_eq!(built.plan.latency_samples(), 0);
    assert_eq!(built.plan.summary().total_latency_frames, 0);

    // 2. Unrouted Return track with L=4096 device in Project
    let mut project = Project::new();
    let mut history = History::new();
    let _t1 = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Track 1".to_owned(),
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
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: ret,
                position: 0,
                kind: ModuleKind::new("test.lat4096").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let compiled = compile(&project, &store, &reg, RATE).unwrap();
    assert_eq!(compiled.summary().total_latency_frames, 0);
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, 0);
}

#[test]
fn mixer_group_send_return_pdc_aligns_all_paths_to_q_max() {
    let reg = pdc_registry();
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
    let group = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrackWithKind {
                    name: "Group".to_owned(),
                    kind: TrackKind::Group,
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
                    parent_group: Some(group),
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
                    parent_group: Some(group),
                },
            )
            .unwrap()
            .created[0],
    );

    // Group L=64, Return L=256, Track B L=128, Track A L=0 + PostFader send to Return
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: group,
                position: 0,
                kind: ModuleKind::new("test.lat64").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: ret,
                position: 0,
                kind: ModuleKind::new("test.lat256").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: track_b,
                position: 0,
                kind: ModuleKind::new("test.lat128").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: track_a,
                position: 0,
                kind: ModuleKind::new("test.impulse").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: track_b,
                position: 0,
                kind: ModuleKind::new("test.impulse").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: track_a,
                sends: vec![SendSpec {
                    target: ret,
                    gain: 0.5,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    let _ = master;

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let compiled = compile(&project, &store, &reg, RATE).unwrap();
    assert_eq!(compiled.summary().total_latency_frames, 256);
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, 256);

    let a_delay = &compiled.plan.delay_plan().buses[&track_a.0];
    let b_delay = &compiled.plan.delay_plan().buses[&track_b.0];
    assert_eq!(a_delay.root_delay_frames, 0);
    assert_eq!(a_delay.edge_delay_frames, 192);
    assert_eq!(b_delay.root_delay_frames, 0);
    assert_eq!(b_delay.edge_delay_frames, 64);

    let out = render_offline(EngineConfig::new(RATE), compiled.plan, 512).unwrap();
    for frame in 0..512 {
        let sample = out[frame * 2];
        if frame == 256 {
            // Track A direct (1.0) + Track A send (0.5) + Track B (1.0) = 2.5
            assert!(
                (sample - 2.5).abs() < 1e-5,
                "expected 2.5 aligned at frame 256, got {sample}"
            );
        } else {
            assert!(
                sample.abs() < 1e-6,
                "unexpected arrival at frame {frame}: {sample}"
            );
        }
    }
}

#[test]
fn bypass_policy_preserving_vs_zero_latency() {
    let reg = pdc_registry();
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Bypass".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let dev = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddDevice {
                    track,
                    position: 0,
                    kind: ModuleKind::new("test.lat128").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track,
                position: 0,
                kind: ModuleKind::new("test.impulse").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetDeviceEnabled {
                id: dev,
                enabled: false,
            },
        )
        .unwrap();

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let preserving = compile_with_policy(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    assert!(
        preserving.diagnostics.is_empty(),
        "{:?}",
        preserving.diagnostics
    );
    assert_eq!(preserving.summary().total_latency_frames, 128);
    let out_p = render_offline(EngineConfig::new(RATE), preserving.plan, 256).unwrap();
    assert!((out_p[128 * 2] - 1.0).abs() < 1e-6);
    assert!(out_p[0].abs() < 1e-6);

    let zero_lat = compile_with_policy(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::ZeroLatencyBypass,
    )
    .unwrap();
    assert_eq!(zero_lat.summary().total_latency_frames, 0);
    let out_z = render_offline(EngineConfig::new(RATE), zero_lat.plan, 256).unwrap();
    assert!((out_z[0] - 1.0).abs() < 1e-6);
}

#[test]
fn pdc_exceeding_max_frames_emits_too_large_latency() {
    let reg = pdc_registry();
    let graph = flat(
        vec![node(1, "test.lat_over")],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "in"), 1.0),
            wire(2, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &reg, RATE);
    assert!(
        built.diagnostics.contains(&GraphDiag::TooLarge("latency")),
        "expected TooLarge(\"latency\"), got {:?}",
        built.diagnostics
    );
}

#[test]
fn loop_wrap_preserves_pdc_delay_history_without_silence_hole() {
    let reg = pdc_registry();
    let mut project = Project::new();
    let mut history = History::new();

    let t_delayed = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Delayed".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let t_dry = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Dry".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let t_parallel = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Parallel".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let t_ret = TrackId(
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

    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: t_delayed,
                position: 0,
                kind: ModuleKind::new("test.const_half").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: t_delayed,
                position: 1,
                kind: ModuleKind::new("test.lat128").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: t_dry,
                position: 0,
                kind: ModuleKind::new("test.const_half").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetTrackSends {
                id: t_dry,
                sends: vec![SendSpec {
                    target: t_ret,
                    gain: 0.5,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddDevice {
                track: t_parallel,
                position: 0,
                kind: ModuleKind::new("test.const_half").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();

    // Intra-graph parallel branch cancellation on Track 3 (lat128 + input-fed root_in_delay = 128).
    let suite_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddSuiteDevice {
                    track: t_parallel,
                    position: 1,
                    kind: ModuleKind::new(purloom_core::SUITE_KIND).unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: purloom_core::SuiteInit(purloom_core::Suite {
                        name: "ParallelPDC".to_owned(),
                        ports: vec![
                            purloom_core::SuitePort {
                                key: purloom_core::ParamKey::new("in").unwrap(),
                                domain: purloom_core::PortDomain::Audio,
                                dir: purloom_core::PortDir::In,
                                channels: 2,
                            },
                            purloom_core::SuitePort {
                                key: purloom_core::ParamKey::new("out").unwrap(),
                                domain: purloom_core::PortDomain::Audio,
                                dir: purloom_core::PortDir::Out,
                                channels: 2,
                            },
                        ],
                        ..Default::default()
                    }),
                },
            )
            .unwrap()
            .created[0],
    );
    let src_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("test.const_half").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let lat_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("test.lat128").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let inv_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("test.invert").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let inv_in_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("test.invert").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    for (from, to) in [
        ((Some(src_id), "out"), (Some(lat_id), "in")),
        ((Some(lat_id), "out"), (None, "out")),
        ((Some(src_id), "out"), (Some(inv_id), "in")),
        ((Some(inv_id), "out"), (None, "out")),
        ((None, "in"), (Some(inv_in_id), "in")),
        ((Some(inv_in_id), "out"), (None, "out")),
    ] {
        history
            .do_(
                &mut project,
                Command::Connect {
                    owner: suite_id,
                    from: purloom_core::End {
                        node: from.0,
                        key: purloom_core::ParamKey::new(from.1).unwrap(),
                    },
                    to: purloom_core::End {
                        node: to.0,
                        key: purloom_core::ParamKey::new(to.1).unwrap(),
                    },
                    amount: 1.0,
                },
            )
            .unwrap();
    }

    let store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let compiled = compile(&project, &store, &reg, RATE).unwrap();
    assert_eq!(compiled.summary().total_latency_frames, 128);
    assert_eq!(
        compiled.plan.delay_plan().buses[&t_dry.0].send_delays[0].delay_frames,
        128
    );

    let (mut engine, mut processor) =
        purloom_engine::Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    engine.set_loop(Some(0..1_000)).unwrap();
    engine.play().unwrap();

    let mut out = vec![0.0_f32; 3_000 * 2];
    for chunk in out.chunks_mut(256 * 2) {
        processor.process(chunk);
    }

    for frame in 128..3_000 {
        let l = out[frame * 2];
        let r = out[frame * 2 + 1];
        assert!(
            (l - 0.75).abs() < 1e-5 && (r - 0.75).abs() < 1e-5,
            "silence hole or discontinuity at frame {frame} (across loop wraps): L={l}, R={r}"
        );
    }

    // Verify Seek resets edge_delay, send.delay, and root_in_delay PDC delay lines.
    let mut seek_proj = Project::new();
    let mut seek_hist = History::new();
    let s_lat = TrackId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddTrack {
                    name: "Lat".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let s_dry = TrackId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddTrack {
                    name: "Dry".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let s_ret = TrackId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddTrackWithKind {
                    name: "Return".to_owned(),
                    kind: TrackKind::Return,
                    parent_group: None,
                },
            )
            .unwrap()
            .created[0],
    );
    seek_hist
        .do_(
            &mut seek_proj,
            Command::AddDevice {
                track: s_lat,
                position: 0,
                kind: ModuleKind::new("test.lat128").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    seek_hist
        .do_(
            &mut seek_proj,
            Command::AddDevice {
                track: s_dry,
                position: 0,
                kind: ModuleKind::new("test.const_half").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    seek_hist
        .do_(
            &mut seek_proj,
            Command::SetTrackSends {
                id: s_dry,
                sends: vec![SendSpec {
                    target: s_ret,
                    gain: 0.5,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            },
        )
        .unwrap();
    let s_suite_track = TrackId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddTrack {
                    name: "SeekSuite".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    seek_hist
        .do_(
            &mut seek_proj,
            Command::AddDevice {
                track: s_suite_track,
                position: 0,
                kind: ModuleKind::new("test.const_half").unwrap(),
                module_version: 1,
                enabled: true,
                params: BTreeMap::new(),
            },
        )
        .unwrap();
    let s_suite = DeviceId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddSuiteDevice {
                    track: s_suite_track,
                    position: 1,
                    kind: ModuleKind::new(purloom_core::SUITE_KIND).unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: purloom_core::SuiteInit(purloom_core::Suite {
                        name: "SeekRootIn".to_owned(),
                        ports: vec![
                            purloom_core::SuitePort {
                                key: purloom_core::ParamKey::new("in").unwrap(),
                                domain: purloom_core::PortDomain::Audio,
                                dir: purloom_core::PortDir::In,
                                channels: 2,
                            },
                            purloom_core::SuitePort {
                                key: purloom_core::ParamKey::new("out").unwrap(),
                                domain: purloom_core::PortDomain::Audio,
                                dir: purloom_core::PortDir::Out,
                                channels: 2,
                            },
                        ],
                        ..Default::default()
                    }),
                },
            )
            .unwrap()
            .created[0],
    );
    let s_lat_node = DeviceId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddNode {
                    owner: s_suite,
                    kind: ModuleKind::new("test.lat128").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let s_inv_a = DeviceId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddNode {
                    owner: s_suite,
                    kind: ModuleKind::new("test.invert").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let s_inv_b = DeviceId(
        seek_hist
            .do_changes(
                &mut seek_proj,
                Command::AddNode {
                    owner: s_suite,
                    kind: ModuleKind::new("test.invert").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    for (from, to) in [
        ((Some(s_lat_node), "out"), (None, "out")),
        ((None, "in"), (Some(s_inv_a), "in")),
        ((Some(s_inv_a), "out"), (Some(s_inv_b), "in")),
        ((Some(s_inv_b), "out"), (None, "out")),
    ] {
        seek_hist
            .do_(
                &mut seek_proj,
                Command::Connect {
                    owner: s_suite,
                    from: purloom_core::End {
                        node: from.0,
                        key: purloom_core::ParamKey::new(from.1).unwrap(),
                    },
                    to: purloom_core::End {
                        node: to.0,
                        key: purloom_core::ParamKey::new(to.1).unwrap(),
                    },
                    amount: 1.0,
                },
            )
            .unwrap();
    }
    let seek_compiled = compile(&seek_proj, &store, &reg, RATE).unwrap();
    let (mut seek_engine, mut seek_proc) =
        purloom_engine::Engine::new(EngineConfig::new(RATE), seek_compiled.plan).unwrap();
    seek_engine.set_loop(Some(0..1_000)).unwrap();
    seek_engine.play().unwrap();
    let mut warm = vec![0.0_f32; 1_500 * 2];
    seek_proc.process(&mut warm);
    assert!((warm[1_100 * 2] - 1.25).abs() < 1e-5);

    seek_engine.seek(0).unwrap();
    let mut after_seek = vec![0.0_f32; 512 * 2];
    seek_proc.process(&mut after_seek);
    assert!(
        after_seek[..128 * 2].iter().all(|&s| s.abs() < 1e-6),
        "Seek must reset PDC delay lines"
    );
    assert!(
        (after_seek[128 * 2] - 1.25).abs() < 1e-5,
        "Expected steady 1.25 after Seek latency warmup"
    );
}

fn check_live_click_after_mixer_pdc(latency: u32) {
    use purloom_core::TrackMix;
    use purloom_engine::{compile_live, host_pair, CueMix, DeviceFormat, ManualClock, PumpConfig};
    use std::sync::Arc;

    let mut project = Project::new();
    let mut history = History::new();
    let mut impulse_track = |name: &str, gain| {
        let id = TrackId(
            history
                .do_changes(&mut project, Command::AddTrack { name: name.into() })
                .unwrap()
                .created[0],
        );
        history
            .do_(
                &mut project,
                Command::SetTrackMix {
                    id,
                    mix: TrackMix {
                        gain,
                        ..TrackMix::default()
                    },
                },
            )
            .unwrap();
        history
            .do_(
                &mut project,
                Command::AddDevice {
                    track: id,
                    position: 0,
                    kind: ModuleKind::new("test.impulse").unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                },
            )
            .unwrap();
        id
    };
    let dry = impulse_track("Dry", 0.25);
    let wet = impulse_track("Wet", 0.5);
    if latency != 0 {
        history
            .do_(
                &mut project,
                Command::AddDevice {
                    track: wet,
                    position: 1,
                    kind: ModuleKind::new(match latency {
                        256 => "test.lat256",
                        4_096 => "test.lat4096",
                        _ => panic!("unsupported delay: {latency}"),
                    })
                    .unwrap(),
                    module_version: 1,
                    enabled: true,
                    params: BTreeMap::new(),
                },
            )
            .unwrap();
    }

    let mut store = AssetStore::new(std::env::temp_dir(), DEFAULT_BUDGET_BYTES);
    let compiled = compile_live(&project, &mut store, &pdc_registry(), RATE).unwrap();
    let delays = compiled.plan.delay_plan();
    assert_eq!(delays.total_latency_frames, latency);
    assert_eq!(delays.buses[&dry.0].intrinsic_latency_frames, 0);
    assert_eq!(delays.buses[&dry.0].edge_delay_frames, latency);
    assert_eq!(delays.buses[&wet.0].intrinsic_latency_frames, latency);
    assert_eq!(delays.buses[&wet.0].edge_delay_frames, 0);

    let config = PumpConfig {
        stage_frames: 113,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 4)
    };
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        config,
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    control.set_cue_mix(CueMix {
        output_pair: Some(1),
        ..CueMix::default()
    });
    control.set_metronome_enabled(true);
    control.play().unwrap();
    let arrival = latency as usize;
    let mut pcm = vec![0.0_f32; 4 * (arrival + 2_000)];
    for chunk in pcm.chunks_mut(257 * 4) {
        pump.render(chunk);
    }
    for (i, frame) in pcm.chunks_exact(4).enumerate() {
        let expected = if i == arrival { 0.75 } else { 0.0 };
        assert!(
            (frame[0] - expected).abs() < 1e-6 && (frame[1] - expected).abs() < 1e-6,
            "unaligned master at {i}: {frame:?}, expected {expected}"
        );
        assert_eq!(frame[2], frame[3]);
    }
    let onset = pcm.chunks_exact(4).position(|frame| frame[2].abs() > 1e-6);
    assert_eq!(
        onset,
        Some(arrival),
        "cue click must coincide with both compensated impulses"
    );
    let telemetry = control.telemetry();
    let raw = telemetry.output_anchors().unwrap();
    let compensated = telemetry.recording_anchors().unwrap();
    assert_eq!(raw.0.frame, 257);
    assert_eq!(raw.1.frame, (arrival + 2_000) as i64);
    assert_eq!(telemetry.position(), raw.1.frame);
    for (render, audible) in [(raw.0, compensated.0), (raw.1, compensated.1)] {
        assert_eq!(audible.frame, render.frame - i64::from(latency));
        assert_eq!(audible.time_ns, render.time_ns);
    }
    let mut malformed = [1_i16; 8];
    pump.render(&mut malformed);
    assert_eq!(malformed, [0; 8]);
    assert!(telemetry.recording_anchors().is_none());
    assert_eq!(telemetry.anchors_before_fault(), Some(raw));
    assert_eq!(
        telemetry.recording_anchors_before_fault(),
        Some(compensated)
    );
}

#[test]
fn live_metronome_pdc_zero_matches_both_impulses() {
    check_live_click_after_mixer_pdc(0);
}

#[test]
fn live_metronome_pdc_256_matches_both_impulses() {
    check_live_click_after_mixer_pdc(256);
}

#[test]
fn live_metronome_pdc_4096_matches_both_impulses() {
    check_live_click_after_mixer_pdc(4096);
}

mod compile_common;

#[derive(Clone, Copy, Debug)]
enum CueTap {
    Dry,
    Wet,
    Both,
    GroupChild,
    GroupOutput,
}

fn check_cue_pdc(tap: CueTap, live: bool) {
    use purloom_audio_io::Pcm;
    use purloom_core::{CueRouting, EdgeFades};
    use purloom_engine::{
        compile_live, host_pair, CueMix, DeviceFormat, ManualClock, MetronomeSynth, PumpConfig,
    };
    use std::sync::Arc;

    const Q: usize = 4_096;
    const TAIL: usize = 2_000;
    const PREVIEW: usize = 37;
    let mut studio = compile_common::Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let dry = studio.track();
    let wet = studio.track();
    for (id, name, amp) in [(dry, "dry.wav", 0.25), (wet, "wet.wav", 0.5)] {
        let mut impulse = vec![0.0; 2 * (Q + TAIL)];
        impulse[..2].fill(amp);
        let asset = studio.float(name, &impulse, 2, RATE);
        studio.clip(id, asset, 0, 0, (Q + TAIL) as i64);
    }
    studio.device(wet, "test.lat4096", 1, true, &[]);
    let grouped = matches!(tap, CueTap::GroupChild | CueTap::GroupOutput);
    let workers = if grouped { 2 } else { 1 };
    let tap_track = if grouped {
        let group = studio.track();
        studio.run(Command::SetTrackKind {
            id: group,
            kind: TrackKind::Group,
        });
        studio.run(Command::SetTrackParent {
            id: dry,
            parent: Some(group),
        });
        studio.device(group, "test.lat64", 1, true, &[]);
        if matches!(tap, CueTap::GroupOutput) {
            group
        } else {
            dry
        }
    } else {
        dry
    };
    let mut routing = CueRouting::default();
    let expected_cue = match tap {
        CueTap::Dry => {
            routing.cued_tracks.insert(dry);
            0.25
        }
        CueTap::Wet => {
            routing.cued_tracks.insert(wet);
            0.5
        }
        CueTap::Both | CueTap::GroupChild | CueTap::GroupOutput => {
            routing.cued_tracks.extend([tap_track, wet]);
            0.75
        }
    };
    studio.run(Command::SetCueRouting { cue: routing });
    let mut store = studio.store(DEFAULT_BUDGET_BYTES);
    let compiled = if live {
        compile_live(&studio.project, &mut store, &pdc_registry(), RATE).unwrap()
    } else {
        purloom_engine::prepare_assets(&studio.project, &mut store, RATE).unwrap();
        compile(&studio.project, &store, &pdc_registry(), RATE).unwrap()
    };
    assert!(compiled.plan.monitor_cue_available());
    let delays = compiled.plan.delay_plan();
    assert_eq!(delays.total_latency_frames, Q as u32);
    assert_eq!(
        delays.buses[&dry.0].edge_delay_frames,
        if grouped { 4032 } else { 4096 }
    );
    assert_eq!(delays.buses[&wet.0].edge_delay_frames, 0);
    let config = PumpConfig {
        stage_frames: 113,
        declick: false,
        ..PumpConfig::new(DeviceFormat::F32, 4)
    };
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE).with_dag_workers(workers),
        config,
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    control.set_cue_mix(CueMix {
        output_pair: Some(1),
        ..CueMix::default()
    });
    control.set_metronome_enabled(live);
    let mut preview = vec![0.0; TAIL * 2];
    preview[2 * PREVIEW..2 * PREVIEW + 2].fill(0.125);
    control
        .preview_start(1, Arc::new(Pcm::new(2, preview.into()).unwrap()))
        .unwrap();
    control.play().unwrap();
    let mut pcm = vec![f32::NAN; 4 * (Q + TAIL)];
    for chunk in pcm.chunks_mut(257 * 4) {
        pump.render(chunk);
        assert!(!control.poll().faulted);
    }

    let mut synth = MetronomeSynth::new(RATE);
    synth.set_enabled(live);
    synth.set_gain(0.2);
    let mut cue = vec![0.0; Q + TAIL];
    synth.render_clicks(&mut cue[Q..], &mut [0.0; TAIL], true);
    cue[Q] += expected_cue;
    cue[PREVIEW] = 0.125;
    for (i, (frame, monitor)) in pcm.chunks_exact(4).zip(cue).enumerate() {
        let master = if i == Q { 0.75 } else { 0.0 };
        for (sample, expected) in frame.iter().zip([master, master, monitor, monitor]) {
            assert!((sample - expected).abs() < 1e-6,
                "{tap:?}, frame {i}, {workers} workers: {frame:?}, expected master {master}, cue {monitor}");
        }
    }
    assert_eq!(control.telemetry().take_peaks(), [0.75; 2]);
}

#[test]
fn live_cue_pdc_dry_track_waits_for_the_master_and_click() {
    check_cue_pdc(CueTap::Dry, true);
}

#[test]
fn live_cue_pdc_wet_track_is_not_compensated_twice() {
    check_cue_pdc(CueTap::Wet, true);
}

#[test]
fn live_cue_pdc_combined_tracks_arrive_together_without_delaying_preview() {
    check_cue_pdc(CueTap::Both, true);
}

#[test]
fn live_cue_pdc_parallel_group_accounts_for_its_own_latency() {
    check_cue_pdc(CueTap::GroupChild, true);
    check_cue_pdc(CueTap::GroupOutput, true);
}

#[test]
fn prepared_plan_sent_to_a_live_host_aligns_cue_without_a_launcher() {
    check_cue_pdc(CueTap::Dry, false);
}

mod cue_transitions {
    use super::{compile_common, pdc_registry, Command, EngineConfig, Project, RATE};
    use purloom_core::{CueRouting, EdgeFades};
    use purloom_engine::{compile_live, host_pair, CueMix, DeviceFormat, ManualClock, PumpConfig};
    use std::sync::Arc;

    const Q: usize = 256;
    const CUT: usize = 61;
    const BEFORE: [f32; 2] = [0.25, -0.375];
    const AFTER: [f32; 2] = [-0.5, 0.125];

    #[derive(Clone, Copy, Debug)]
    enum Change {
        Swap,
        Seek,
        Loop,
    }

    fn check(change: Change) {
        let mut studio = compile_common::Studio::new();
        studio.run(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            ..EdgeFades::LEGACY
        }));
        let dry = studio.track();
        let slow = studio.track();
        let mut samples = vec![0.0; 2 * 1600];
        samples[2 * 19..2 * 20].copy_from_slice(&BEFORE);
        samples[2 * 538..2 * 539].copy_from_slice(&AFTER);
        let asset = studio.float("guide.wav", &samples, 2, RATE);
        studio.clip(dry, asset, 0, 0, 1600);
        studio.device(slow, "test.lat256", 1, true, &[]);
        studio.run(Command::SetCueRouting {
            cue: CueRouting {
                cued_tracks: [dry].into(),
                ..CueRouting::default()
            },
        });
        let mut store = studio.store(compile_common::BUDGET);
        let registry = pdc_registry();
        let mut compile = |project: &Project| {
            let plan = compile_live(project, &mut store, &registry, RATE)
                .unwrap()
                .plan;
            assert_eq!(plan.delay_plan().buses[&dry.0].edge_delay_frames, Q as u32);
            plan
        };
        let (mut control, mut pump) = host_pair(
            EngineConfig::new(RATE),
            PumpConfig {
                stage_frames: 37,
                declick: false,
                ..PumpConfig::new(DeviceFormat::F32, 4)
            },
            compile(&studio.project),
            Arc::new(ManualClock::new(0)),
        )
        .unwrap();
        control.set_cue_mix(CueMix {
            output_pair: Some(1),
            ..CueMix::default()
        });
        if matches!(change, Change::Loop) {
            control.set_loop(Some(7..98)).unwrap();
            control.seek(7).unwrap();
        }
        control.play().unwrap();
        let mut pcm = vec![f32::NAN; 4 * 900];
        pump.render(&mut pcm[..4 * CUT]);
        match change {
            Change::Swap => {
                studio.track();
                control.swap_plan(compile(&studio.project)).unwrap();
            }
            Change::Seek => control.seek(512).unwrap(),
            Change::Loop => {}
        }
        for block in pcm[4 * CUT..].chunks_mut(4 * 103) {
            pump.render(block);
            assert!(!control.poll().faulted);
        }
        for (frame, quad) in pcm.chunks_exact(4).enumerate() {
            let [l, r] = match change {
                Change::Swap if frame == Q + 19 => BEFORE,
                Change::Swap if frame == Q + 538 => AFTER,
                Change::Seek if frame == CUT + Q + (538 - 512) => AFTER,
                Change::Loop if frame >= Q && (frame - Q) % 91 == 19 - 7 => BEFORE,
                _ => [0.0; 2],
            };
            assert_eq!(quad, [l, r, l, r], "{change:?}, frame {frame}");
        }
    }

    #[test]
    fn live_cue_pdc_same_latency_swap_keeps_the_queued_stereo_hit() {
        check(Change::Swap);
    }

    #[test]
    fn live_cue_pdc_seek_drops_the_queued_hit_not_the_new_one() {
        check(Change::Seek);
    }

    #[test]
    fn live_cue_pdc_short_loop_preserves_each_pending_hit_once() {
        check(Change::Loop);
    }
}

mod cue_retarget {
    use super::{compile_common, BTreeMap, Command, EngineConfig, ModuleRegistry, RATE};
    use purloom_core::{CueRouting, EdgeFades};
    use purloom_engine::{
        compile_live_with_plugin_latencies, host_pair, DeviceFormat, ManualClock, PumpConfig,
    };
    use std::sync::Arc;
    use Pick::*;

    const BLOCK: usize = 5_117;
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Pick {
        Guide,
        Other,
        Off,
    }

    fn check(steps: &[(u32, Pick)]) {
        let mut studio = compile_common::Studio::new();
        studio.run(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            ..EdgeFades::LEGACY
        }));
        let guide = studio.track();
        let other = studio.track();
        let plugin = studio.track();
        let frames = BLOCK * (steps.len() + 1);
        let signal: Vec<_> = (0..frames)
            .flat_map(|i| {
                let phase = std::f32::consts::TAU * (i % 261) as f32 / 261.0;
                [0.25, 0.5 + 0.125 * phase.cos()]
            })
            .collect();
        let dry = studio.float("guide.wav", &signal, 2, RATE);
        let alternate = studio.float("other.wav", &[-0.125, -0.375].repeat(frames), 2, RATE);
        studio.clip(guide, dry, 0, 0, frames as i64);
        studio.clip(other, alternate, 0, 0, frames as i64);
        studio.mix(other, 1.0, 0.0, true, false);

        let mut store = studio.store(compile_common::BUDGET);
        let registry = ModuleRegistry::builtin();
        let mut plan = |(q, pick)| {
            let mut cue = CueRouting {
                output_bus: Some(guide),
                ..CueRouting::default()
            };
            match pick {
                Guide => {
                    cue.cued_tracks.insert(guide);
                }
                Other => {
                    cue.cued_tracks.insert(other);
                }
                Off => {}
            }
            if *studio.project.cue_routing() != cue {
                studio.run(Command::SetCueRouting { cue });
            }
            let map = BTreeMap::from([(plugin.0, q)]);
            let compiled = compile_live_with_plugin_latencies(
                &studio.project,
                &mut store,
                &registry,
                RATE,
                &map,
            )
            .unwrap();
            assert_eq!(compiled.plan.delay_plan().total_latency_frames, q);
            compiled.plan
        };
        let (mut control, mut pump) = host_pair(
            EngineConfig::new(RATE),
            PumpConfig {
                stage_frames: 83,
                declick: false,
                ..PumpConfig::new(DeviceFormat::F32, 4)
            },
            plan(steps[0]),
            Arc::new(ManualClock::new(0)),
        )
        .unwrap();
        control.play().unwrap();
        let mut pcm = vec![f32::NAN; 4 * BLOCK];
        let mut previous: Option<f32> = None;
        for (round, &(q, pick)) in steps.iter().enumerate() {
            if round > 0 {
                control.swap_plan(plan((q, pick))).unwrap();
            }
            let new_send = round == 0 || steps[round - 1].1 != pick;
            for chunk in pcm.chunks_mut(4 * 239) {
                pump.render(chunk);
                assert!(!control.poll().faulted);
            }
            let q = q as usize;
            for (i, frame) in pcm.chunks_exact(4).enumerate() {
                let expected = match pick {
                    _ if new_send && i < q => [0.0, 0.0],
                    Guide => [frame[0], frame[1]],
                    Other => [-0.125, -0.375],
                    Off => [0.0, 0.0],
                };
                assert_eq!(
                    &frame[2..],
                    expected,
                    "block {round}, Q{q}, {pick:?}, frame {i}"
                );
                if round > 0 || i >= q {
                    assert_eq!(frame[0], 0.25);
                    if let Some(last) = previous {
                        assert!(
                            (frame[1] - last).abs() < 0.01,
                            "master jump at block {round}, frame {i}"
                        );
                    }
                    previous = Some(frame[1]);
                }
            }
            let t = (round + 1) * BLOCK - 1 - q;
            assert_eq!(
                &pcm[4 * BLOCK - 4..4 * BLOCK - 2],
                &signal[2 * t..2 * t + 2]
            );
        }
    }

    #[test]
    fn live_cue_pdc_stays_continuous_when_the_first_long_delay_appears_and_disappears() {
        check(&[(0, Guide), (4096, Guide), (0, Guide)]);
    }
    #[test]
    fn live_cue_pdc_follows_a_growing_tap_without_a_hole() {
        check(&[(256, Guide), (4096, Guide), (0, Guide)]);
    }
    #[test]
    fn live_cue_pdc_a_new_selection_cannot_inherit_another_tracks_ring() {
        check(&[(256, Guide), (256, Other), (256, Off), (256, Guide)]);
    }
}

#[test]
#[ignore = "release callback timing; run on an idle machine"]
fn six_passes_of_delayed_cue_and_click_at_a_128_frame_device_period() {
    use purloom_core::{CueRouting, EdgeFades};
    use purloom_engine::{
        compile_live, host_pair, CueMix, DeviceFormat, ManualClock, MetronomeSynth, PumpConfig,
    };
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const BAR: usize = 96_000;
    const Q: usize = 4_096;
    const PERIOD: usize = 128;
    const BLOCKS: usize = (6 * BAR + Q) / PERIOD;

    let mut studio = compile_common::Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let wave: Vec<_> = (0..BAR)
        .map(|i| {
            let phase = std::f64::consts::TAU * 997.0 * (i as f64) / f64::from(RATE);
            (0.0125 * phase.sin()) as f32
        })
        .collect();
    let stereo: Vec<_> = wave.iter().flat_map(|&s| [s, -s]).collect();
    let asset = studio.float("loop.wav", &stereo, 2, RATE);
    let mut cue = CueRouting::default();
    for i in 0..16 {
        let track = studio.track();
        studio.clip(track, asset, 0, 0, BAR as i64);
        cue.cued_tracks.insert(track);
        if i == 0 {
            studio.device(track, "test.lat4096", 1, true, &[]);
        }
    }
    studio.run(Command::SetCueRouting { cue });
    let mut store = studio.store(DEFAULT_BUDGET_BYTES);
    let compiled = compile_live(&studio.project, &mut store, &pdc_registry(), RATE).unwrap();
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, Q as u32);
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig {
            stage_frames: PERIOD,
            declick: false,
            ..PumpConfig::new(DeviceFormat::F32, 4)
        },
        compiled.plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    control.set_cue_mix(CueMix {
        output_pair: Some(1),
        ..CueMix::default()
    });
    control.set_loop(Some(0..BAR as i64)).unwrap();
    control.set_metronome_enabled(true);
    control.play().unwrap();
    let mut times = Vec::with_capacity(BLOCKS);
    let mut output = vec![f32::NAN; BLOCKS * PERIOD * 4];
    for block in output.chunks_exact_mut(PERIOD * 4) {
        let start = Instant::now();
        pump.render(block);
        times.push(start.elapsed());
        assert!(!control.poll().faulted);
    }
    let mut synth = MetronomeSynth::new(RATE);
    synth.set_enabled(true);
    synth.set_gain(0.2);
    let mut click = vec![0.0; BAR];
    synth.render_clicks(&mut click, &mut vec![0.0; BAR], true);
    for (frame, sample) in output.chunks_exact(4).enumerate() {
        let (dry, beat) = if frame < Q {
            (0.0, 0.0)
        } else {
            let i = (frame - Q) % BAR;
            (16.0 * wave[i], click[i])
        };
        for (&got, want) in sample.iter().zip([dry, -dry, dry + beat, -dry + beat]) {
            assert!(
                (got - want).abs() < 1e-6,
                "frame {frame}: {sample:?}, dry {dry}, click {beat}"
            );
        }
    }
    let deadline = Duration::from_secs_f64(PERIOD as f64 / f64::from(RATE));
    times.sort_unstable();
    let total: Duration = times.iter().sum();
    let late = times.iter().filter(|&&t| t > deadline).count();
    eprintln!("16 tracks + 4 outs, {BLOCKS} callbacks, {total:?} render, p50 {:?}, p95 {:?}, p99 {:?}, max {:?}; {late} over {deadline:?}",
        times[BLOCKS/2], times[BLOCKS*95/100], times[BLOCKS*99/100], times[BLOCKS-1]);
    assert!(total < deadline * BLOCKS as u32);
}

#[path = "pdc_routing/mixed_sources.rs"]
mod mixed_sources;

mod count_in_pdc {
    use super::{
        compile_common::Studio, BTreeMap, Command, EngineConfig, ModuleRegistry,
        DEFAULT_BUDGET_BYTES, RATE,
    };
    use purloom_core::EdgeFades;
    use purloom_engine::{
        compile_live_with_plugin_latencies, host_pair, ClickMix, Clock, CountInSpec, CueMix,
        DeviceFormat, DriverEvent, HostControl, ManualClock, OutputAnchor, Pump, PumpConfig,
        RenderPlan,
    };
    use std::sync::Arc;

    const N: usize = 3_000; // A bar of 1/32 at 120 bpm.
    const Q: usize = 4_096;
    const MARKER: usize = 1_440;
    const DAC: u64 = 3_500_000;
    const HIT: f32 = 0.375;

    fn plan(q: usize) -> RenderPlan {
        let mut s = Studio::new();
        s.run(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            ..EdgeFades::LEGACY
        }));
        let dry = s.track();
        let slow = s.track();
        let mut pulse = vec![0.0; 2 * (MARKER + Q)];
        pulse[2 * MARKER..2 * MARKER + 2].fill(HIT);
        let asset = s.float("entry.wav", &pulse, 2, RATE);
        s.clip(dry, asset, 0, 0, (MARKER + Q) as i64);
        let plan = compile_live_with_plugin_latencies(
            &s.project,
            &mut s.store(DEFAULT_BUDGET_BYTES),
            &ModuleRegistry::builtin(),
            RATE,
            &BTreeMap::from([(slow.0, q as u32)]),
        )
        .unwrap()
        .plan;
        assert_eq!(plan.delay_plan().total_latency_frames as usize, q);
        plan
    }

    struct Rig {
        host: HostControl,
        pump: Pump,
        clock: Arc<ManualClock>,
    }

    impl Rig {
        fn new() -> Self {
            let clock = Arc::new(ManualClock::new(1_000_000));
            let config = PumpConfig {
                stage_frames: 113,
                ..PumpConfig::new(DeviceFormat::F32, 4)
            };
            let (host, pump) =
                host_pair(EngineConfig::new(RATE), config, plan(Q), clock.clone()).unwrap();
            host.set_cue_mix(CueMix {
                output_pair: Some(1),
                ..CueMix::default()
            });
            Self { host, pump, clock }
        }

        fn start(&mut self) -> u64 {
            let spec = CountInSpec::new(1, 120_000, 1, 32).unwrap();
            self.host.play_after_count_in(MARKER as i64, spec).unwrap();
            spec.id()
        }

        fn render(&mut self, frames: usize) -> Vec<f32> {
            let mut out = vec![f32::NAN; 4 * frames];
            self.pump.render_with_output_delay(&mut out, DAC);
            self.clock
                .advance(frames as u64 * 1_000_000_000 / u64::from(RATE));
            assert!(self.host.telemetry().fault_cause().is_none());
            out
        }

        fn verify_entry(&mut self, q: usize) {
            let id = self.start();
            let origin = self.clock.now_ns();
            let lead = self.render(N + q);
            assert!(lead.chunks_exact(4).all(|f| f[..2] == [0.0; 2]));
            assert!(lead[..4 * q].iter().all(|&x| x == 0.0));
            assert!(lead[4 * q + 2].abs() > 1e-6);
            let p = self.host.telemetry().count_in_progress(id).unwrap();
            assert!(
                p.start.is_none() && !p.cancelled,
                "no audible music yet: {p:?}"
            );
            assert_eq!(
                p.heartbeat_ns,
                origin + DAC + (N + q) as u64 * 1_000_000_000 / u64::from(RATE)
            );

            let after = self.render(64);
            assert_eq!(after[..4], [HIT, HIT, 0.0, 0.0]);
            assert!(after[4..].iter().all(|&x| x == 0.0));
            let p = self.host.telemetry().count_in_progress(id).unwrap();
            assert_eq!(
                p.start,
                Some(OutputAnchor {
                    frame: MARKER as i64 - q as i64,
                    time_ns: origin + DAC + 62_500_000,
                })
            );
        }
    }

    #[test]
    fn first_audible_sample_commits_the_original_not_the_delayed_anchor() {
        Rig::new().verify_entry(Q);
    }

    #[test]
    fn no_pending_hit_survives_a_change_in_the_inaudible_window() {
        #[derive(Clone, Copy, Debug)]
        enum Change {
            ClickMute,
            Stop,
            Cancel,
            Latency,
            Lost,
        }
        for change in [
            Change::ClickMute,
            Change::Stop,
            Change::Cancel,
            Change::Latency,
            Change::Lost,
        ] {
            for elapsed in [N + 200, N + Q - 1] {
                let mut rig = Rig::new();
                let id = rig.start();
                let lead = rig.render(elapsed);
                assert!(lead.chunks_exact(4).all(|f| f[..2] == [0.0; 2]));
                let output = rig.host.telemetry();
                match change {
                    Change::ClickMute => rig.host.set_click_mix(ClickMix {
                        gain: 0.0,
                        ..ClickMix::default()
                    }),
                    Change::Stop => rig.host.stop().unwrap(),
                    Change::Cancel => output.cancel_count_in(id),
                    Change::Latency => rig.host.swap_plan(plan(512)).unwrap(),
                    Change::Lost => output.report(DriverEvent::LOST),
                }
                let tail = rig.render(Q + 128);
                let p = output.count_in_progress(id).unwrap();
                assert!(
                    p.cancelled && p.start.is_none(),
                    "{change:?} at {elapsed}: {p:?}"
                );
                assert!(!output.is_playing());
                assert!(
                    tail.iter().all(|&x| x == 0.0),
                    "cold entry leaked: {change:?} at {elapsed}"
                );
                rig.host.poll();
                if !matches!(change, Change::Lost) {
                    rig.host.set_click_mix(ClickMix::default());
                    rig.verify_entry(if matches!(change, Change::Latency) {
                        512
                    } else {
                        Q
                    });
                }
            }
        }
    }
}
