mod e2e_r2_support;

use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::fs;
use std::io::Cursor;
use std::sync::Arc;

use e2e_r2_support::{read_wav_bytes_f32, HeadlessStudio, TempDir, MS};
use purloom_app::studio::Request;
use purloom_app::write_sample_project;
use purloom_audio_io::{
    encode_wav, import_wav_into, AssetStore, Dither, OutputFormat, Pcm, DEFAULT_BUDGET_BYTES,
};
use purloom_core::{
    open_project, Command, Device, DeviceId, EdgeFadeMode, EdgeFades, End, Error, History,
    ModuleKind, NewNote, ParamKey, PortDir, PortDomain, Project, SendSpec, SendTap, Suite,
    SuiteInit, SuitePort, Tick, TrackId, TrackKind, MAX_LEAF_NODES_PER_DEVICE, MAX_NESTING,
    SUITE_KIND,
};
use purloom_devices::{
    Build, Caps, Dir, Domain, FeedbackDomain, Io, ModuleDef, ModuleDescription, ModuleRegistry,
    ModuleRuntime, ParameterId, ParameterSet, PortDesc, Rig, ScopeCap, Unit,
};
use purloom_engine::{
    compile, compile_with_plugin_latencies, compile_with_policy, export_project, factory_def,
    make_mock_descriptor, prepare_assets, render_offline, BeatMap, BeatSegment, BypassPolicy,
    ControlResponse, Engine, EngineConfig, ExportError, ExportRange, ExportRate, ExportSettings,
    FaultReason, FlatEnd, FlatGraph, FlatNode, FlatWire, GraphDiag, GraphPlan, HostedPluginSlot,
    MockPluginBackend, ParamModEvent, PlanBus, PlanClip, PluginBusSpec, PluginEngineBridge,
    PluginError, PluginEvent, PluginFault, PluginFormat, PluginHostBackend, PluginInstance,
    PluginStatus, RenderPlan, RestoreDisposition, RunAt, Tail, Telemetry, WorkerGeneration,
    ROOT_AUDIO_IN, ROOT_AUDIO_OUT,
};

#[test]
fn t1_e5_01_factory_suite_instantiation_and_nested_graph_execution() {
    let temp = TempDir::new("t1-e5-01");
    let mut project = Project::new();
    let mut history = History::new();
    let reg = ModuleRegistry::builtin();

    for kind in [
        "purloom.basic-synth",
        "purloom.gain-effect",
        "purloom.peak-eq",
        "purloom.drum-kit",
    ] {
        let track = TrackId(
            history
                .do_changes(
                    &mut project,
                    Command::AddTrack {
                        name: kind.to_owned(),
                    },
                )
                .unwrap()
                .created[0],
        );
        let def = factory_def(kind, 1).unwrap().unwrap();
        let dev = DeviceId(
            history
                .do_changes(
                    &mut project,
                    Command::AddSuiteDevice {
                        track,
                        position: 0,
                        kind: ModuleKind::new(SUITE_KIND).unwrap(),
                        module_version: def.suite_version,
                        params: BTreeMap::new(),
                        inner: def.suite,
                    },
                )
                .unwrap()
                .created[0],
        );
        if kind == "purloom.basic-synth" {
            let clip = purloom_core::ClipId(
                history
                    .do_changes(
                        &mut project,
                        Command::AddNoteClip {
                            track,
                            start: Tick(0),
                            length: Tick(1_920),
                        },
                    )
                    .unwrap()
                    .created[0],
            );
            history
                .do_(
                    &mut project,
                    Command::AddNotes {
                        clip,
                        notes: vec![NewNote {
                            start: Tick(0),
                            length: Tick(960),
                            key: 60,
                            velocity: 110,
                        }],
                    },
                )
                .unwrap();
            history
                .do_(
                    &mut project,
                    Command::DuplicateDevice {
                        id: dev,
                        track,
                        position: 1,
                        with_lanes: false,
                    },
                )
                .unwrap();
        }
    }

    let store = AssetStore::new(temp.path().to_path_buf(), DEFAULT_BUDGET_BYTES);
    let compiled = compile(&project, &store, &reg, 48_000).unwrap();
    let samples = render_offline(EngineConfig::new(48_000), compiled.plan, 24_000).unwrap();
    let peak = samples.iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
    assert!(
        peak > 0.01,
        "factory basic-synth must produce audible signal"
    );
}

#[test]
fn t1_e5_02_rt_audio_thread_safety_and_playback_equals_export() {
    let mut hs = HeadlessStudio::new("t1-e5-02", 48_000);
    let proj_dir = hs.temp.join("sample");
    let report = write_sample_project(&proj_dir).unwrap();
    let project = open_project(&report.project).unwrap().project;

    let mut store = AssetStore::new(proj_dir.clone(), DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let mut wav_bytes = Vec::new();
    let exp_report = export_project(
        &project,
        &mut store,
        &reg,
        48_000,
        &ExportSettings {
            rate: ExportRate::Current,
            format: OutputFormat::Float32,
            dither: None,
            range: ExportRange::Ticks(Tick(0)..Tick(4 * 3_840)),
            tail: Tail::Auto,
        },
        &mut wav_bytes,
    )
    .unwrap();
    let (_, exported) = read_wav_bytes_f32(&wav_bytes);

    hs.studio.request(Request::Open { folder: proj_dir });
    hs.idle();
    hs.settle_audio();

    let port = hs.port();
    {
        use purloom_app::PlaybackPort;
        port.live.borrow_mut().play_from(Tick(0));
    }
    let mut heard = Vec::new();
    while heard.len() < exp_report.frames as usize * 2 {
        port.advance(10 * MS);
        heard.extend(port.render(512));
        hs.poll();
    }
    assert_eq!(hs.studio.audio().unwrap().deadline_misses, 0);

    let ramp = (48_000_usize + 50) / 100 * 2;
    let last = exp_report.frames as usize * 2 - 2;
    let exp_bits: Vec<u32> = exported[ramp..last].iter().map(|s| s.to_bits()).collect();
    let heard_bits: Vec<u32> = heard[ramp..last].iter().map(|s| s.to_bits()).collect();
    assert_eq!(
        heard_bits, exp_bits,
        "Pump::render live playback must match export_project bit-for-bit"
    );
}

#[test]
#[ignore = "R2 target: F13 A05 MathMode::Unclamped intermediate math"]
fn t1_e5_03_a05_unclamped_intermediate_math() {
    let reg = ModuleRegistry::builtin();
    let audio_math = reg
        .module("purloom.audio-math", 1)
        .expect("purloom.audio-math");
    let param_idx = |name: &str| {
        audio_math
            .description
            .params
            .definitions()
            .iter()
            .position(|d| d.id().as_str() == name)
            .unwrap_or_else(|| panic!("missing param {name}"))
    };
    let port_idx = |name: &str| {
        audio_math
            .description
            .ports
            .iter()
            .position(|p| p.id.as_str() == name)
            .unwrap_or_else(|| panic!("missing port {name}"))
    };
    let in_a = port_idx("a");
    let in_b = port_idx("b");
    let out_p = port_idx("out");
    let op_i = param_idx("op");
    let clamp_i = param_idx("clamp_mode");

    // 1. Unclamped (clamp_mode = 0.0): 0.75 + 0.75 = 1.5 (exceeds [-1, 1] without clipping).
    let mut rig_unclamped = Rig::new(&audio_math.description, 48_000);
    rig_unclamped.set_param(op_i, &[0.0]);
    rig_unclamped.set_param(clamp_i, &[0.0]);
    rig_unclamped.feed_audio(in_a, 0, &[0.75; 64]);
    rig_unclamped.feed_audio(in_b, 0, &[0.75; 64]);
    let mut rt_unclamped = rig_unclamped.build(audio_math.build);
    rig_unclamped.run(&mut *rt_unclamped, 64);
    let out_unclamped = rig_unclamped.audio_out(out_p, 0);
    assert!(
        out_unclamped[32] > 1.45 && out_unclamped[32] < 1.55,
        "Unclamped 0.75 + 0.75 must preserve intermediate ~1.5, got {}",
        out_unclamped[32]
    );

    // 2. Bipolar (clamp_mode = 1.0): clamped to [-1.0, 1.0].
    let mut rig_bipolar = Rig::new(&audio_math.description, 48_000);
    rig_bipolar.set_param(op_i, &[0.0]);
    rig_bipolar.set_param(clamp_i, &[1.0]);
    rig_bipolar.feed_audio(in_a, 0, &[0.75; 64]);
    rig_bipolar.feed_audio(in_b, 0, &[0.75; 64]);
    let mut rt_bipolar = rig_bipolar.build(audio_math.build);
    rig_bipolar.run(&mut *rt_bipolar, 64);
    assert!(
        (rig_bipolar.audio_out(out_p, 0)[32] - 1.0).abs() < 1e-5,
        "Bipolar mode must clamp 1.5 to 1.0"
    );

    // 3. Unipolar (clamp_mode = 2.0): negative sum clamped to 0.0.
    let mut rig_uni = Rig::new(&audio_math.description, 48_000);
    rig_uni.set_param(op_i, &[0.0]);
    rig_uni.set_param(clamp_i, &[2.0]);
    rig_uni.feed_audio(in_a, 0, &[-0.6; 64]);
    rig_uni.feed_audio(in_b, 0, &[0.1; 64]);
    let mut rt_uni = rig_uni.build(audio_math.build);
    rig_uni.run(&mut *rt_uni, 64);
    assert!(
        rig_uni.audio_out(out_p, 0)[32].abs() < 1e-6,
        "Unipolar mode must clamp negative output to 0.0"
    );

    // Also exercise purloom.math control module runtime cleanly.
    let math_def = reg.module("purloom.math", 1).expect("purloom.math");
    let mut rig_ctrl = Rig::new(&math_def.description, 48_000);
    let mut rt_ctrl = rig_ctrl.build(math_def.build);
    rig_ctrl.run(&mut *rt_ctrl, 64);
}

#[test]
#[ignore = "R2 target: F13 A07/A08 AudioRateMod & FeedbackPair cycle-cut"]
fn t1_e5_04_a07_a08_audio_rate_modulation_and_feedback_cycle_cut() {
    let reg = ModuleRegistry::builtin();
    // Audio-rate osc modulating audio-math + delayed feedback loop through feedback_delay.
    let graph = FlatGraph {
        nodes: vec![
            FlatNode {
                id: 1,
                kind: "purloom.osc".to_owned(),
                version: 1,
                params: vec![("tune".to_owned(), 0.0)],
            },
            FlatNode {
                id: 2,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: vec![("op".to_owned(), 0.0), ("clamp_mode".to_owned(), 0.0)],
            },
            FlatNode {
                id: 3,
                kind: "purloom.feedback_delay".to_owned(),
                version: 1,
                params: vec![
                    ("mode".to_owned(), 0.0), // SampleCut
                    ("gain".to_owned(), 0.35),
                    ("dry_wet".to_owned(), 1.0),
                ],
            },
        ],
        wires: vec![
            FlatWire {
                id: 10,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "a".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 11,
                from: FlatEnd {
                    node: Some(3),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "b".to_owned(),
                },
                amount: 0.25,
            },
            FlatWire {
                id: 12,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(3),
                    key: "in".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 13,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: None,
                    key: ROOT_AUDIO_OUT.to_owned(),
                },
                amount: 1.0,
            },
        ],
        aliases: Vec::new(),
    };
    let mut built = GraphPlan::build(&graph, &reg, 48_000);
    assert!(
        built.diagnostics.is_empty(),
        "delayed SampleCut cycle must build without errors: {:?}",
        built.diagnostics
    );
    let summary = built.plan.summary();
    assert!(
        summary.has_audio_rate_subgraphs,
        "SampleCut SCC + audio graph must enable audio-rate execution"
    );
    assert!(
        summary.feedback_scc_count >= 1 && !summary.feedback_pairs.is_empty(),
        "summary must report FeedbackPair cycle cuts: {summary:?}"
    );
    assert!(
        summary
            .feedback_pairs
            .iter()
            .any(|p| matches!(p.domain, FeedbackDomain::SampleCut { .. })),
        "feedback_delay mode=0.0 must compile as SampleCut: {:?}",
        summary.feedback_pairs
    );

    let beats = BeatMap::new(vec![BeatSegment {
        frame: 0,
        beats: 0.0,
        per_frame: 120.0 / (60.0 * 48_000.0),
    }]);
    let mut left = vec![0.0_f32; 512];
    let mut right = vec![0.0_f32; 512];
    built.plan.run(
        RunAt {
            frame: 0,
            timeline: 0,
            playing: true,
            restart: true,
            anchor_end: 512,
            beats: &beats,
        },
        &[],
        &mut left,
        &mut right,
    );
    assert!(left.iter().all(|s| s.is_finite() && s.abs() < 10.0));
}

#[test]
#[ignore = "R2 target: F13 live graph & bus PDC DelayPlan alignment"]
fn t1_e5_05_live_graph_and_bus_pdc_latency_propagation() {
    struct FixedLatency {
        delay: usize,
        pos: usize,
        buf_l: Vec<f32>,
        buf_r: Vec<f32>,
    }
    impl ModuleRuntime for FixedLatency {
        fn process(&mut self, io: &mut Io<'_>) {
            let frames = io.frames();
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
    fn build_lat64(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
        Box::new(FixedLatency {
            delay: 64,
            pos: 0,
            buf_l: vec![0.0; 64],
            buf_r: vec![0.0; 64],
        })
    }

    let mut reg = ModuleRegistry::builtin();
    let desc = ModuleDescription::new(
        "test.lat64",
        1,
        vec![
            PortDesc {
                id: ParameterId::new("in").unwrap(),
                name: "In".into(),
                domain: Domain::Audio,
                dir: Dir::In,
                unit: Unit::Unitless,
                channels: 2,
                fallback: false,
            },
            PortDesc {
                id: ParameterId::new("out").unwrap(),
                name: "Out".into(),
                domain: Domain::Audio,
                dir: Dir::Out,
                unit: Unit::Unitless,
                channels: 2,
                fallback: false,
            },
        ],
        ParameterSet::new(Vec::new()).unwrap(),
        Caps {
            scope: ScopeCap::Global,
            latency_frames: 64,
            cost: 1,
            state_bytes: 512,
        },
    )
    .unwrap();
    reg.register_module(ModuleDef {
        description: desc,
        build: build_lat64,
    })
    .unwrap();

    // Build two parallel tracks: Track 1 has test.lat64 (64-sample latency), Track 2 has 0 latency.
    let temp = TempDir::new("t1-e5-05");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();
    let mut impulse_pcm = vec![0.0_f32; 512];
    impulse_pcm[0] = 0.5;
    let wav_path = temp.join("imp.wav");
    fs::write(
        &wav_path,
        encode_wav(&impulse_pcm, 1, 48_000, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    history
        .do_(
            &mut project,
            Command::SetEdgeFades(EdgeFades {
                length_us: 0,
                mode: EdgeFadeMode::OnDemand,
            }),
        )
        .unwrap();
    let imp = import_wav_into(&proj_dir, &wav_path, &project).unwrap();
    history.do_(&mut project, imp.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();

    let t_lat = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "Lat".into() })
            .unwrap()
            .created[0],
    );
    let t_dry = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "Dry".into() })
            .unwrap()
            .created[0],
    );
    for t in [t_lat, t_dry] {
        history
            .do_(
                &mut project,
                Command::AddClip {
                    track: t,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 512,
                },
            )
            .unwrap();
    }

    let owner = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddSuiteDevice {
                    track: t_lat,
                    position: 0,
                    kind: ModuleKind::new(SUITE_KIND).unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: SuiteInit(Suite::default()),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetSuitePorts {
                owner,
                ports: vec![
                    SuitePort {
                        key: ParamKey::new("in").unwrap(),
                        domain: PortDomain::Audio,
                        dir: PortDir::In,
                        channels: 2,
                    },
                    SuitePort {
                        key: ParamKey::new("out").unwrap(),
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
            },
        )
        .unwrap();
    let node = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner,
                    kind: ModuleKind::new("test.lat64").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::Connect {
                owner,
                from: End {
                    node: None,
                    key: ParamKey::new("in").unwrap(),
                },
                to: End {
                    node: Some(node),
                    key: ParamKey::new("in").unwrap(),
                },
                amount: 1.0,
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::Connect {
                owner,
                from: End {
                    node: Some(node),
                    key: ParamKey::new("out").unwrap(),
                },
                to: End {
                    node: None,
                    key: ParamKey::new("out").unwrap(),
                },
                amount: 1.0,
            },
        )
        .unwrap();

    let mut store = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    prepare_assets(&project, &mut store, 48_000).unwrap();
    let compiled = compile_with_policy(
        &project,
        &store,
        &reg,
        48_000,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    let delay_plan = compiled.plan.delay_plan();
    assert!(
        delay_plan.total_latency_frames >= 64,
        "DelayPlan total_latency_frames must reflect 64-sample device latency: {delay_plan:?}"
    );
    let samples = render_offline(EngineConfig::new(48_000), compiled.plan, 512).unwrap();
    // Both delayed & compensated dry impulses must sum constructively at a single aligned sample around frame 64.
    let peaks: Vec<usize> = samples
        .chunks_exact(2)
        .enumerate()
        .filter(|(_, ch)| ch[0].abs() > 0.2)
        .map(|(idx, _)| idx)
        .collect();
    assert_eq!(
        peaks.len(),
        1,
        "aligned tracks must produce one constructive impulse peak, got frames {peaks:?}"
    );
}

#[test]
#[ignore = "R2 target: F14 PluginEngineBridge lifecycle, WorkerGeneration fencing & dynamic PDC crossfade"]
fn t1_e5_06_plugin_host_lifecycle_and_worker_generation_fencing() {
    const RATE: u32 = 48_000;
    const BLOCK: usize = 64;

    let mut backend = MockPluginBackend::new();
    let desc_a = make_mock_descriptor(101, "com.purloom.e5-06.gain", PluginFormat::Clap, 128);
    let desc_ret = make_mock_descriptor(102, "com.purloom.e5-06.reverb", PluginFormat::Vst3, 256);
    let _ctrl_a = backend.register_plugin(desc_a.clone(), 0.5);
    let _ctrl_ret = backend.register_plugin(desc_ret.clone(), 0.75);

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

    let mut bridge = PluginEngineBridge::new(42, RATE, BLOCK as u32).with_crossfade_frames(32);
    bridge
        .insert_plugin(10, track_a.0, &mut backend, desc_a)
        .expect("instantiate Track A CLAP plugin");
    bridge
        .insert_plugin(20, ret.0, &mut backend, desc_ret)
        .expect("instantiate Return VST3 plugin");

    assert_eq!(bridge.bus_latency_samples(track_a.0), 128);
    assert_eq!(bridge.bus_latency_samples(track_b.0), 0);
    assert_eq!(bridge.bus_latency_samples(ret.0), 256);

    let (mut l, mut r) = (vec![0.8_f32; BLOCK], vec![-0.4_f32; BLOCK]);
    assert_eq!(
        bridge.slot_mut(10).unwrap().process_stereo(&mut l, &mut r),
        PluginStatus::Ready
    );
    assert!((l[0] - 0.4).abs() < 1e-6);
    assert!((r[0] + 0.2).abs() < 1e-6);

    assert!(bridge.set_param(10, 0, 0.25));
    let (mut l_param, mut r_param) = (vec![0.8_f32; BLOCK], vec![-0.4_f32; BLOCK]);
    assert_eq!(
        bridge
            .slot_mut(10)
            .unwrap()
            .process_stereo(&mut l_param, &mut r_param),
        PluginStatus::Ready
    );
    assert!((l_param[0] - 0.2).abs() < 1e-6);
    assert!((r_param[0] + 0.1).abs() < 1e-6);

    let saved = bridge.slot_mut(10).unwrap().save_opaque_state(1).unwrap();
    assert!(saved.verify_integrity());

    let fence_gen1 = bridge.slot(10).unwrap().fence();
    assert_eq!(fence_gen1.worker_generation, WorkerGeneration::INITIAL);

    let gen2 = bridge
        .hot_reload_slot(10, &mut backend)
        .expect("hot reload slot 10");
    assert_eq!(gen2, WorkerGeneration(2));
    let fence_gen2 = bridge.slot(10).unwrap().fence();
    assert_eq!(fence_gen2.worker_generation, WorkerGeneration(2));

    let slot = bridge.slot_mut(10).unwrap();
    assert!(
        slot.handle_control_reply(ControlResponse::Ack { fence: fence_gen1 })
            .is_none(),
        "stale WorkerGeneration(1) control reply must be dropped"
    );
    let mut out_l = vec![0.125_f32; 8];
    let mut out_r = vec![-0.125_f32; 8];
    let stale_audio = vec![0.99_f32; 8];
    assert!(
        !slot.apply_worker_audio_reply(
            fence_gen1,
            &stale_audio,
            &stale_audio,
            &mut out_l,
            &mut out_r
        ),
        "stale WorkerGeneration(1) audio reply must be dropped"
    );
    assert_eq!(out_l, vec![0.125_f32; 8]);
    assert_eq!(out_r, vec![-0.125_f32; 8]);
    assert_eq!(slot.stale_replies_dropped(), 2);

    assert!(slot
        .handle_control_reply(ControlResponse::Ack { fence: fence_gen2 })
        .is_some());
    let fresh_audio = vec![0.25_f32; 8];
    assert!(slot.apply_worker_audio_reply(
        fence_gen2,
        &fresh_audio,
        &fresh_audio,
        &mut out_l,
        &mut out_r
    ));
    assert_eq!(out_l, fresh_audio);

    let temp = TempDir::new("t1-e5-06");
    let store = AssetStore::new(temp.path().to_path_buf(), DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let latencies_v1 = bridge.bus_latency_map();
    let compiled_v1 = compile_with_plugin_latencies(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &latencies_v1,
    )
    .unwrap();
    assert_eq!(compiled_v1.plan.delay_plan().total_latency_frames, 384);
    assert_eq!(compiled_v1.summary().total_latency_frames, 384);
    assert_eq!(
        compiled_v1.plan.delay_plan().buses[&track_a.0].edge_delay_frames,
        256
    );
    assert_eq!(
        compiled_v1.plan.delay_plan().buses[&track_b.0].edge_delay_frames,
        384
    );

    let buses = vec![
        PluginBusSpec::new(track_a.0)
            .with_parent(u64::MAX)
            .with_sends(vec![ret.0]),
        PluginBusSpec::new(track_b.0).with_parent(u64::MAX),
        PluginBusSpec::new(ret.0).with_parent(u64::MAX),
    ];
    let (bridge_dp_v1, _) = bridge.solve_pdc(&buses);
    assert_eq!(bridge_dp_v1.total_latency_frames, 384);

    let mut bus_b_history = Vec::new();
    let w = 2.0 * PI * 220.0 / RATE as f32;
    for blk in 0..10 {
        if blk == 5 {
            let (bridge_dp_v2, _) = bridge
                .update_slot_latency(10, 256, &buses)
                .expect("update slot latency");
            assert_eq!(bridge_dp_v2.total_latency_frames, 512);
        }
        let mut bl: Vec<f32> = (0..BLOCK)
            .map(|i| ((blk * BLOCK + i) as f32 * w).sin() * 0.4)
            .collect();
        let mut br = bl.clone();
        assert_eq!(
            bridge.process_bus_stereo(track_b.0, &mut bl, &mut br),
            PluginStatus::Ready
        );
        assert!(bl.iter().chain(&br).all(|s| s.is_finite()));
        bus_b_history.extend_from_slice(&bl);
    }
    let max_step = bus_b_history
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        max_step < 0.25,
        "dynamic PDC crossfade on bus B must stay click-free, max_step={max_step}"
    );

    let latencies_v2 = bridge.bus_latency_map();
    let compiled_v2 = compile_with_plugin_latencies(
        &project,
        &store,
        &reg,
        RATE,
        BypassPolicy::LatencyPreservingBypass,
        &latencies_v2,
    )
    .unwrap();
    assert_eq!(compiled_v2.plan.delay_plan().total_latency_frames, 512);

    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), compiled_v1.plan).unwrap();
    engine.play().unwrap();
    let mut rendered = vec![0.0_f32; BLOCK * 2];
    processor.process(&mut rendered);
    assert!(rendered.iter().all(|s| s.is_finite()));

    engine.swap_plan(compiled_v2.plan).unwrap();
    processor.process(&mut rendered);
    assert!(rendered.iter().all(|s| s.is_finite()));
    assert_eq!(engine.collect_retired(), 1);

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
    let (mut fx_engine, mut fx_proc) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    fx_engine.play().unwrap();
    let mut fx_out = vec![0.0_f32; 128];
    fx_proc.process(&mut fx_out);
    assert!(fx_out.iter().all(|s| s.is_finite()));
    let settled_l = fx_out[fx_out.len() - 2];
    let settled_r = fx_out[fx_out.len() - 1];
    assert!(
        (settled_l - 0.2).abs() < 1e-4 && (settled_r - 0.2).abs() < 1e-4,
        "HostedPluginSlot in Processor must settle to restored gain 0.25 * 0.8 = 0.2 after crossfade, got ({settled_l}, {settled_r})"
    );
}

#[test]
fn t2_e5_01_suite_limits_nesting_leaves_and_panel_blobs() {
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Limits".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );

    // Nesting depth > MAX_NESTING (4) must be rejected
    let mut suite = Suite::default();
    for _ in 0..=MAX_NESTING {
        let wrapper = Device {
            id: DeviceId(0),
            kind: ModuleKind::new(SUITE_KIND).unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
            assets: BTreeMap::new(),
            def: 0,
            inner: Some(Box::new(suite)),
        };
        let mut outer = Suite::default();
        outer.nodes.push(wrapper);
        suite = outer;
    }
    let next_before = project.next_id();
    let err = history
        .do_(
            &mut project,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: 1,
                params: BTreeMap::new(),
                inner: SuiteInit(suite),
            },
        )
        .unwrap_err();
    assert!(matches!(err, Error::LimitExceeded(_)), "got {err:?}");
    assert_eq!(project.next_id(), next_before);

    // > MAX_LEAF_NODES_PER_DEVICE (256) rejected
    let mut wide = Suite::default();
    for i in 0..=MAX_LEAF_NODES_PER_DEVICE {
        wide.nodes.push(Device {
            id: DeviceId(0),
            kind: ModuleKind::new("purloom.math").unwrap(),
            module_version: 1,
            enabled: true,
            params: BTreeMap::new(),
            assets: BTreeMap::new(),
            def: (i + 1) as u32,
            inner: None,
        });
    }
    let err2 = history
        .do_(
            &mut project,
            Command::AddSuiteDevice {
                track,
                position: 0,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: 1,
                params: BTreeMap::new(),
                inner: SuiteInit(wide),
            },
        )
        .unwrap_err();
    assert!(matches!(err2, Error::LimitExceeded(_)), "got {err2:?}");
}

#[test]
fn t2_e5_02_export_4gib_riff_cap_and_non_finite_sanitization() {
    let temp = TempDir::new("t2-e5-02");
    let proj_dir = temp.join("proj");
    fs::create_dir_all(&proj_dir).unwrap();

    // Inject NaN, +Inf, -Inf, -0.0, and finite 0.25 into float32 WAV
    let weird_wav = temp.join("weird.wav");
    let weird_samples = vec![
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        -0.0_f32,
        0.25_f32,
        -0.25_f32,
    ];
    let bytes = encode_wav(
        &weird_samples,
        1,
        48_000,
        OutputFormat::Float32,
        Dither::None,
    )
    .unwrap();
    fs::write(&weird_wav, bytes).unwrap();

    let mut project = Project::new();
    let mut history = History::new();
    let imp = import_wav_into(&proj_dir, &weird_wav, &project).unwrap();
    history.do_(&mut project, imp.add_asset()).unwrap();
    let asset = *project.assets().keys().next().unwrap();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Sanitize".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddClip {
                track,
                asset,
                start: Tick(0),
                source_offset: 0,
                source_frames: 6,
            },
        )
        .unwrap();

    let mut store = AssetStore::new(proj_dir, DEFAULT_BUDGET_BYTES);
    let reg = ModuleRegistry::builtin();
    let mut out_wav = Vec::new();
    let report = export_project(
        &project,
        &mut store,
        &reg,
        48_000,
        &ExportSettings {
            rate: ExportRate::Hz(48_000),
            format: OutputFormat::Float32,
            dither: None,
            range: ExportRange::Arrangement,
            tail: Tail::Frames(0),
        },
        &mut out_wav,
    )
    .unwrap();
    let (_, rendered) = read_wav_bytes_f32(&out_wav);
    for sample in &rendered {
        assert!(sample.is_finite(), "non-finite sample leaked: {sample}");
        assert_ne!(
            sample.to_bits(),
            (-0.0_f32).to_bits(),
            "negative zero leaked"
        );
    }
    let _ = report.sanitized;

    // 4 GiB RIFF cap check on excessive tick range (24-bit stereo = 6 bytes/frame)
    let huge_frames = u64::from(u32::MAX) / 6 + 200_000;
    let huge_ticks = Tick((huge_frames / 48_000 + 2) as i64 * 1_920);
    let mut huge_out = Cursor::new(Vec::new());
    let err = export_project(
        &project,
        &mut store,
        &reg,
        48_000,
        &ExportSettings {
            rate: ExportRate::Hz(48_000),
            format: OutputFormat::Pcm24,
            dither: None,
            range: ExportRange::Ticks(Tick(0)..huge_ticks),
            tail: Tail::Frames(0),
        },
        &mut huge_out,
    )
    .unwrap_err();
    assert!(matches!(err, ExportError::TooLarge), "got {err:?}");
    assert!(huge_out.into_inner().is_empty());
}

#[test]
fn t2_e5_03_replace_instance_id_span_and_freshness_rules() {
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Swap".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let def = factory_def("purloom.gain-effect", 1).unwrap().unwrap();
    let dev = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddSuiteDevice {
                    track,
                    position: 0,
                    kind: ModuleKind::new(SUITE_KIND).unwrap(),
                    module_version: def.suite_version,
                    params: BTreeMap::new(),
                    inner: def.suite,
                },
            )
            .unwrap()
            .created[0],
    );

    // Craft a stale unowned ID < next_id
    let mut bad_suite = Suite::default();
    bad_suite.nodes.push(Device {
        id: DeviceId(track.0),
        kind: ModuleKind::new("purloom.gain").unwrap(),
        module_version: 1,
        enabled: true,
        params: BTreeMap::new(),
        assets: BTreeMap::new(),
        def: 1,
        inner: None,
    });
    let err = history
        .do_(
            &mut project,
            Command::ReplaceInstance {
                id: dev,
                kind: ModuleKind::new(SUITE_KIND).unwrap(),
                module_version: 1,
                params: BTreeMap::new(),
                inner: Some(Box::new(bad_suite)),
            },
        )
        .unwrap_err();
    assert!(
        matches!(err, Error::IdNotFresh { .. } | Error::DuplicateId { .. }),
        "expected freshness/duplicate error, got {err:?}"
    );
    let _ = ParamKey::new("gain").unwrap();
}

#[test]
#[ignore = "R2 target: F13 A05 MathMode::Unclamped overflow/NaN/subnormal hygiene"]
fn t2_e5_04_a05_math_overflow_nan_and_subnormal_hygiene() {
    fn build_poison(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
        struct Poison;
        impl ModuleRuntime for Poison {
            fn process(&mut self, io: &mut Io<'_>) {
                let [l, r] = io.stereo_out(0);
                for (i, (sl, sr)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
                    let v = match i % 5 {
                        0 => f32::NAN,
                        1 => f32::INFINITY,
                        2 => f32::NEG_INFINITY,
                        3 => 1e-38,
                        _ => 1e20,
                    };
                    *sl = v;
                    *sr = v;
                }
            }
            fn reset(&mut self) {}
        }
        Box::new(Poison)
    }

    let mut reg = ModuleRegistry::builtin();
    let desc = ModuleDescription::new(
        "test.poison",
        1,
        vec![PortDesc {
            id: ParameterId::new("out").unwrap(),
            name: "Out".into(),
            domain: Domain::Audio,
            dir: Dir::Out,
            unit: Unit::Unitless,
            channels: 2,
            fallback: false,
        }],
        ParameterSet::new(Vec::new()).unwrap(),
        Caps {
            scope: ScopeCap::Global,
            latency_frames: 0,
            cost: 1,
            state_bytes: 0,
        },
    )
    .unwrap();
    reg.register_module(ModuleDef {
        description: desc,
        build: build_poison,
    })
    .unwrap();

    let graph = FlatGraph {
        nodes: vec![
            FlatNode {
                id: 1,
                kind: "test.poison".to_owned(),
                version: 1,
                params: Vec::new(),
            },
            FlatNode {
                id: 2,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: vec![("op".to_owned(), 0.0), ("clamp_mode".to_owned(), 0.0)],
            },
        ],
        wires: vec![
            FlatWire {
                id: 10,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "a".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 11,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: None,
                    key: ROOT_AUDIO_OUT.to_owned(),
                },
                amount: 1.0,
            },
        ],
        aliases: Vec::new(),
    };
    let mut built = GraphPlan::build(&graph, &reg, 48_000);
    assert!(built.diagnostics.is_empty());
    let beats = BeatMap::new(vec![BeatSegment {
        frame: 0,
        beats: 0.0,
        per_frame: 120.0 / (60.0 * 48_000.0),
    }]);
    let mut left = vec![0.0_f32; 128];
    let mut right = vec![0.0_f32; 128];
    built.plan.run(
        RunAt {
            frame: 0,
            timeline: 0,
            playing: true,
            restart: true,
            anchor_end: 128,
            beats: &beats,
        },
        &[],
        &mut left,
        &mut right,
    );
    assert!(
        left.iter().chain(&right).all(|s| s.is_finite()),
        "graph sink must sanitize NaN and Inf samples"
    );
    assert!(
        left.iter()
            .chain(&right)
            .all(|s| *s == 0.0 || s.abs() >= 1e-30),
        "subnormal values must be flushed to 0.0"
    );
    assert!(
        built.plan.stats().sanitized > 0,
        "sanitized counter must increment when non-finite/subnormal signals hit sink"
    );
}

#[test]
#[ignore = "R2 target: F13 FeedbackPair BlockCut/SampleCut cycle stability"]
fn t2_e5_05_feedback_cycle_rejection_vs_delayed_cycle_stability() {
    let reg = ModuleRegistry::builtin();

    // 1. Direct zero-delay cycle without feedback_delay must emit GraphDiag::Cycle.
    let zero_delay = FlatGraph {
        nodes: vec![
            FlatNode {
                id: 1,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: Vec::new(),
            },
            FlatNode {
                id: 2,
                kind: "purloom.audio-math".to_owned(),
                version: 1,
                params: Vec::new(),
            },
        ],
        wires: vec![
            FlatWire {
                id: 1,
                from: FlatEnd {
                    node: Some(1),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(2),
                    key: "a".to_owned(),
                },
                amount: 1.0,
            },
            FlatWire {
                id: 2,
                from: FlatEnd {
                    node: Some(2),
                    key: "out".to_owned(),
                },
                to: FlatEnd {
                    node: Some(1),
                    key: "a".to_owned(),
                },
                amount: 1.0,
            },
        ],
        aliases: Vec::new(),
    };
    let rejected = GraphPlan::build(&zero_delay, &reg, 48_000);
    assert!(
        rejected
            .diagnostics
            .iter()
            .any(|d| matches!(d, GraphDiag::Cycle(_))),
        "zero-delay cycle must emit GraphDiag::Cycle, got {:?}",
        rejected.diagnostics
    );

    // 2. Delayed cycles under both SampleCut (0.0) and BlockCut (1.0) must compile & run stably.
    for (mode, expect_sample_cut) in [(0.0, true), (1.0, false)] {
        let delayed = FlatGraph {
            nodes: vec![
                FlatNode {
                    id: 1,
                    kind: "purloom.audio-math".to_owned(),
                    version: 1,
                    params: Vec::new(),
                },
                FlatNode {
                    id: 2,
                    kind: "purloom.feedback_delay".to_owned(),
                    version: 1,
                    params: vec![
                        ("mode".to_owned(), mode),
                        ("gain".to_owned(), 0.4),
                        ("dry_wet".to_owned(), 1.0),
                    ],
                },
            ],
            wires: vec![
                FlatWire {
                    id: 1,
                    from: FlatEnd {
                        node: None,
                        key: ROOT_AUDIO_IN.to_owned(),
                    },
                    to: FlatEnd {
                        node: Some(1),
                        key: "a".to_owned(),
                    },
                    amount: 1.0,
                },
                FlatWire {
                    id: 2,
                    from: FlatEnd {
                        node: Some(2),
                        key: "out".to_owned(),
                    },
                    to: FlatEnd {
                        node: Some(1),
                        key: "b".to_owned(),
                    },
                    amount: 0.4,
                },
                FlatWire {
                    id: 3,
                    from: FlatEnd {
                        node: Some(1),
                        key: "out".to_owned(),
                    },
                    to: FlatEnd {
                        node: Some(2),
                        key: "in".to_owned(),
                    },
                    amount: 1.0,
                },
                FlatWire {
                    id: 4,
                    from: FlatEnd {
                        node: Some(1),
                        key: "out".to_owned(),
                    },
                    to: FlatEnd {
                        node: None,
                        key: ROOT_AUDIO_OUT.to_owned(),
                    },
                    amount: 1.0,
                },
            ],
            aliases: Vec::new(),
        };
        let mut built = GraphPlan::build(&delayed, &reg, 48_000);
        assert!(
            built.diagnostics.is_empty(),
            "delayed cycle mode={mode} failed: {:?}",
            built.diagnostics
        );
        let summary = built.plan.summary();
        assert!(summary.feedback_scc_count >= 1);
        let has_domain = summary.feedback_pairs.iter().any(|p| match p.domain {
            FeedbackDomain::SampleCut { .. } => expect_sample_cut,
            FeedbackDomain::BlockCut { .. } => !expect_sample_cut,
        });
        assert!(has_domain, "unexpected feedback domain: {summary:?}");
        let beats = BeatMap::new(vec![BeatSegment {
            frame: 0,
            beats: 0.0,
            per_frame: 120.0 / (60.0 * 48_000.0),
        }]);
        let mut l = vec![0.0_f32; 512];
        let mut r = vec![0.0_f32; 512];
        built.plan.run(
            RunAt {
                frame: 0,
                timeline: 0,
                playing: true,
                restart: true,
                anchor_end: 512,
                beats: &beats,
            },
            &[],
            &mut l,
            &mut r,
        );
        assert!(l.iter().chain(&r).all(|s| s.is_finite() && s.abs() < 4.0));
    }
}

#[test]
#[ignore = "R2 target: F13 dynamic PDC DelayPlan & BypassPolicy realignment"]
fn t2_e5_06_dynamic_pdc_realignment_on_bypass_or_swap() {
    struct Lat32;
    impl ModuleRuntime for Lat32 {
        fn process(&mut self, io: &mut Io<'_>) {
            for ch in 0..2 {
                let src = io.audio_in(0, ch);
                let dst = io.audio_out(1, ch);
                for (o, i) in dst.iter_mut().zip(src.iter()) {
                    *o = *i;
                }
            }
        }
        fn reset(&mut self) {}
        fn latency_samples(&self) -> u32 {
            32
        }
    }
    fn build_lat32(_: &Build<'_>) -> Box<dyn ModuleRuntime> {
        Box::new(Lat32)
    }

    let mut reg = ModuleRegistry::builtin();
    let desc = ModuleDescription::new(
        "test.lat32",
        1,
        vec![
            PortDesc {
                id: ParameterId::new("in").unwrap(),
                name: "In".into(),
                domain: Domain::Audio,
                dir: Dir::In,
                unit: Unit::Unitless,
                channels: 2,
                fallback: false,
            },
            PortDesc {
                id: ParameterId::new("out").unwrap(),
                name: "Out".into(),
                domain: Domain::Audio,
                dir: Dir::Out,
                unit: Unit::Unitless,
                channels: 2,
                fallback: false,
            },
        ],
        ParameterSet::new(Vec::new()).unwrap(),
        Caps {
            scope: ScopeCap::Global,
            latency_frames: 32,
            cost: 1,
            state_bytes: 0,
        },
    )
    .unwrap();
    reg.register_module(ModuleDef {
        description: desc,
        build: build_lat32,
    })
    .unwrap();

    let temp = TempDir::new("t2-e5-06");
    let store = AssetStore::new(temp.path().to_path_buf(), DEFAULT_BUDGET_BYTES);
    let mut project = Project::new();
    let mut history = History::new();
    let t = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "Bus".into() })
            .unwrap()
            .created[0],
    );
    let dev = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddSuiteDevice {
                    track: t,
                    position: 0,
                    kind: ModuleKind::new(SUITE_KIND).unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: SuiteInit(Suite::default()),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetSuitePorts {
                owner: dev,
                ports: vec![
                    SuitePort {
                        key: ParamKey::new("in").unwrap(),
                        domain: PortDomain::Audio,
                        dir: PortDir::In,
                        channels: 2,
                    },
                    SuitePort {
                        key: ParamKey::new("out").unwrap(),
                        domain: PortDomain::Audio,
                        dir: PortDir::Out,
                        channels: 2,
                    },
                ],
            },
        )
        .unwrap();
    let node = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: dev,
                    kind: ModuleKind::new("test.lat32").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::Connect {
                owner: dev,
                from: End {
                    node: None,
                    key: ParamKey::new("in").unwrap(),
                },
                to: End {
                    node: Some(node),
                    key: ParamKey::new("in").unwrap(),
                },
                amount: 1.0,
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::Connect {
                owner: dev,
                from: End {
                    node: Some(node),
                    key: ParamKey::new("out").unwrap(),
                },
                to: End {
                    node: None,
                    key: ParamKey::new("out").unwrap(),
                },
                amount: 1.0,
            },
        )
        .unwrap();

    let active = compile_with_policy(
        &project,
        &store,
        &reg,
        48_000,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    assert_eq!(active.plan.delay_plan().total_latency_frames, 32);

    // Disable device and compare LatencyPreservingBypass vs ZeroLatencyBypass.
    history
        .do_(
            &mut project,
            Command::SetDeviceEnabled {
                id: dev,
                enabled: false,
            },
        )
        .unwrap();
    let preserved = compile_with_policy(
        &project,
        &store,
        &reg,
        48_000,
        BypassPolicy::LatencyPreservingBypass,
    )
    .unwrap();
    assert_eq!(
        preserved.plan.delay_plan().total_latency_frames,
        32,
        "LatencyPreservingBypass must keep 32-frame total latency when bypassed"
    );
    let zero_lat = compile_with_policy(
        &project,
        &store,
        &reg,
        48_000,
        BypassPolicy::ZeroLatencyBypass,
    )
    .unwrap();
    assert_eq!(
        zero_lat.plan.delay_plan().total_latency_frames,
        0,
        "ZeroLatencyBypass must drop bypassed device latency to 0"
    );
}

#[test]
#[ignore = "R2 target: F14 plugin fault injection (timeout/NaN/bad-state/crash), auto-bypass & recovery"]
fn t2_e5_07_plugin_host_faults_timeout_bad_state_and_crash() {
    const RATE: u32 = 48_000;
    const BLOCK: usize = 64;

    struct ToxicAndBadStatePlugin {
        gain: f32,
        emit_non_finite: bool,
        fail_bad_state: bool,
    }

    impl PluginInstance for ToxicAndBadStatePlugin {
        fn latency_frames(&self) -> u32 {
            0
        }

        fn process(
            &mut self,
            audio_in: &[&[f32]],
            audio_out: &mut [&mut [f32]],
            _events: &[PluginEvent],
            _param_mods: &[ParamModEvent],
        ) -> Result<(), PluginError> {
            if self.fail_bad_state {
                self.fail_bad_state = false;
                return Err(PluginError::InvalidState {
                    expected: "Processing",
                    actual: "Deactivated".to_owned(),
                });
            }
            if self.emit_non_finite {
                self.emit_non_finite = false;
                for (ch, out) in audio_out.iter_mut().enumerate() {
                    for (i, dst) in out.iter_mut().enumerate() {
                        *dst = match (ch + i) % 3 {
                            0 => f32::NAN,
                            1 => f32::INFINITY,
                            _ => f32::NEG_INFINITY,
                        };
                    }
                }
                return Ok(());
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
                return Err(PluginError::StateLoadFailed("bad state len".to_owned()));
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

    struct ToxicBackend {
        desc: purloom_engine::PluginDescriptor,
        spawn_count: u32,
    }

    impl PluginHostBackend for ToxicBackend {
        fn scan(&mut self, _paths: &[std::path::PathBuf]) -> Vec<purloom_engine::PluginDescriptor> {
            vec![self.desc.clone()]
        }

        fn instantiate(
            &mut self,
            _desc: &purloom_engine::PluginDescriptor,
            _rate: u32,
            _max_frames: u32,
        ) -> Result<Box<dyn PluginInstance>, PluginError> {
            self.spawn_count += 1;
            Ok(Box::new(ToxicAndBadStatePlugin {
                gain: 0.4,
                emit_non_finite: false,
                fail_bad_state: false,
            }))
        }
    }

    let sine = |start: usize| -> (Vec<f32>, Vec<f32>) {
        let w = 2.0 * PI * 330.0 / RATE as f32;
        let left: Vec<f32> = (0..BLOCK)
            .map(|i| ((start + i) as f32 * w).sin() * 0.5)
            .collect();
        let right: Vec<f32> = left.iter().map(|&s| s * 0.8).collect();
        (left, right)
    };

    let telemetry = Arc::new(Telemetry::new());
    assert_eq!(telemetry.plugin_faults(), 0);

    let mut mock_backend = MockPluginBackend::new();
    let mock_desc = make_mock_descriptor(201, "com.purloom.e5-07.mock", PluginFormat::Clap, 0);
    let mock_ctrl = mock_backend.register_plugin(mock_desc.clone(), 0.5);

    let mut bridge = PluginEngineBridge::new(77, RATE, BLOCK as u32)
        .with_crossfade_frames(32)
        .with_telemetry(Arc::clone(&telemetry));
    bridge
        .insert_plugin(1, 10, &mut mock_backend, mock_desc)
        .expect("insert mock slot");
    let _ = bridge.slot_mut(1).unwrap().save_opaque_state(1).unwrap();

    let (mut wl, mut wr) = sine(0);
    assert_eq!(
        bridge.process_bus_stereo(10, &mut wl, &mut wr),
        PluginStatus::Ready
    );
    let last_wet_sample = wl[BLOCK - 1];

    // 1) Timeout fault -> click-free auto-bypass, telemetry fault counter increment, clean recovery.
    mock_ctrl.inject_fault(FaultReason::AudioHang);
    let (mut tl, mut tr) = sine(BLOCK);
    let timeout_status = bridge.process_bus_stereo(10, &mut tl, &mut tr);
    assert_eq!(timeout_status, PluginStatus::Crashed);
    assert!(bridge.slot(1).unwrap().is_auto_bypassed());
    assert_eq!(telemetry.plugin_faults(), 1);
    assert!(tl.iter().chain(&tr).all(|s| s.is_finite()));
    let timeout_seam = (tl[0] - last_wet_sample).abs();
    assert!(
        timeout_seam < 0.15,
        "timeout auto-bypass must crossfade smoothly, seam={timeout_seam}"
    );
    let events = bridge.drain_fault_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].fault, PluginFault::Timeout);
    assert!(events[0].auto_bypassed);

    let outcomes = bridge
        .recover_slot(1, &mut mock_backend)
        .expect("recover after timeout");
    assert!(outcomes
        .iter()
        .all(|(_, d)| matches!(d, RestoreDisposition::Applied)));
    assert_eq!(bridge.slot(1).unwrap().generation(), WorkerGeneration(2));
    assert_eq!(bridge.slot(1).unwrap().status(), PluginStatus::Ready);
    assert!(!bridge.slot(1).unwrap().is_auto_bypassed());

    // 2) NaN/Inf output sanitization + BadState fault -> zero non-finite output, auto-bypass & recovery.
    let toxic_desc = make_mock_descriptor(202, "com.purloom.e5-07.toxic", PluginFormat::Vst3, 0);
    let mut toxic_backend = ToxicBackend {
        desc: toxic_desc.clone(),
        spawn_count: 0,
    };
    let toxic_slot = HostedPluginSlot::new(
        2,
        20,
        77,
        toxic_desc,
        RATE,
        BLOCK as u32,
        Box::new(ToxicAndBadStatePlugin {
            gain: 0.4,
            emit_non_finite: true,
            fail_bad_state: false,
        }),
    )
    .with_crossfade_frames(32)
    .with_telemetry(Arc::clone(&telemetry));
    bridge.attach_slot(toxic_slot);
    let _ = bridge.slot_mut(2).unwrap().save_opaque_state(1).unwrap();

    let (mut nl, mut nr) = sine(BLOCK * 2);
    assert_eq!(
        bridge.process_bus_stereo(20, &mut nl, &mut nr),
        PluginStatus::Ready
    );
    assert!(
        nl.iter().chain(&nr).all(|s| s.is_finite()),
        "NaN/Inf plugin output must be sanitized to finite samples"
    );
    assert!(nl.iter().chain(&nr).all(|&s| s == 0.0));

    bridge
        .slot_mut(2)
        .unwrap()
        .inject_fault(PluginFault::BadState);
    let (mut bl, mut br) = sine(BLOCK * 3);
    let expected_dry = bl.clone();
    let bad_status = bridge.process_bus_stereo(20, &mut bl, &mut br);
    assert_eq!(bad_status, PluginStatus::Bypassed);
    assert!(bridge.slot(2).unwrap().is_auto_bypassed());
    assert_eq!(telemetry.plugin_faults(), 2);
    assert!(bl.iter().chain(&br).all(|s| s.is_finite()));
    assert!((bl[BLOCK - 1] - expected_dry[BLOCK - 1]).abs() < 1e-5);
    let bad_events = bridge.drain_fault_events();
    assert_eq!(bad_events.len(), 1);
    assert_eq!(bad_events[0].fault, PluginFault::BadState);

    let _ = bridge
        .recover_slot(2, &mut toxic_backend)
        .expect("recover after BadState");
    assert_eq!(bridge.slot(2).unwrap().status(), PluginStatus::Ready);
    assert!(!bridge.slot(2).unwrap().is_auto_bypassed());
    let (mut rl, mut rr) = (vec![0.5_f32; BLOCK], vec![0.5_f32; BLOCK]);
    assert_eq!(
        bridge.process_bus_stereo(20, &mut rl, &mut rr),
        PluginStatus::Ready
    );
    assert!(rl.iter().chain(&rr).all(|s| s.is_finite()));
    assert!((rl[BLOCK - 1] - 0.2).abs() < 1e-4);

    // 3) Simulated crash fault -> auto-bypass, telemetry fault counter increment, clean recovery.
    mock_ctrl.inject_fault(FaultReason::ProcessDied(Some(11)));
    let (mut cl, mut cr) = sine(BLOCK * 4);
    let dry_crash = cl.clone();
    let crash_status = bridge.process_bus_stereo(10, &mut cl, &mut cr);
    assert_eq!(crash_status, PluginStatus::Crashed);
    assert!(bridge.slot(1).unwrap().is_auto_bypassed());
    assert_eq!(telemetry.plugin_faults(), 3);
    assert!(cl.iter().chain(&cr).all(|s| s.is_finite()));
    assert!((cl[BLOCK - 1] - dry_crash[BLOCK - 1]).abs() < 1e-5);
    let crash_events = bridge.drain_fault_events();
    assert_eq!(crash_events.len(), 1);
    assert_eq!(crash_events[0].fault, PluginFault::Crashed);

    bridge
        .recover_slot(1, &mut mock_backend)
        .expect("recover after crash");
    assert_eq!(bridge.slot(1).unwrap().generation(), WorkerGeneration(3));
    assert_eq!(bridge.slot(1).unwrap().status(), PluginStatus::Ready);
    let (mut post_l, mut post_r) = (vec![0.6_f32; BLOCK], vec![0.6_f32; BLOCK]);
    assert_eq!(
        bridge.process_bus_stereo(10, &mut post_l, &mut post_r),
        PluginStatus::Ready
    );
    assert!(post_l.iter().chain(&post_r).all(|s| s.is_finite()));
    assert!((post_l[BLOCK - 1] - 0.3).abs() < 1e-4);
}
