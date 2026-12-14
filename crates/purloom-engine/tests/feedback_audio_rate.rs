mod graph_common;

use std::collections::BTreeMap;

use graph_common::{flat, node, noise, random_sizes, silence, wire, with, Host, RATE, ROOT};
use purloom_core::{
    Command, DeviceId, End, History, ModuleKind, ParamKey, PortDir, PortDomain, Project, Suite,
    SuiteInit, SuitePort, TrackId, Wire, WireId, SUITE_KIND,
};
use purloom_devices::{FeedbackDomain, ModuleRegistry};
use purloom_engine::{check_connection, GraphDiag, GraphPlan, ROOT_AUDIO_IN, ROOT_AUDIO_OUT};

#[test]
fn block_cut_feedback_loop_is_accepted_bounded_and_callback_size_invariant() {
    let reg = ModuleRegistry::builtin();
    // ROOT_AUDIO_IN -> audio_math(a) -> feedback_delay(mode=1.0, gain=0.5, dry_wet=1.0) -> audio_math(b) -> ROOT_AUDIO_OUT
    let math = with(
        with(
            with(node(1, "purloom.audio-math"), "op", 0.0),
            "scale",
            0.5 + 1.0 / 32.0,
        ),
        "mix",
        0.5,
    );
    let mut fb = node(2, "purloom.feedback_delay");
    fb = with(fb, "mode", 1.0); // BlockCut(32)
    fb = with(fb, "delay", 0.0);
    fb = with(fb, "gain", 0.75); // normalized 0.75 in [-1, 1] => +0.5
    fb = with(fb, "dry_wet", 1.0);

    let graph = flat(
        vec![math, fb],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "a"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(2), "out"), (Some(1), "b"), 1.0),
            wire(4, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );

    let (first, second) = (
        GraphPlan::build(&graph, &reg, RATE),
        GraphPlan::build(&graph, &reg, RATE),
    );
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
    assert_eq!(first.plan.summary().feedback_scc_count, 1);
    assert!(first
        .plan
        .summary()
        .feedback_pairs
        .iter()
        .any(|p| matches!(p.domain, FeedbackDomain::BlockCut { period_frames: 32 })));

    let mut input = vec![[0.0_f32; 2]; 300];
    input[0] = [1.0, 1.0];
    let whole = Host::new(first.plan, RATE).render(&input, &[], &[300]);
    let cuts = random_sizes(0xBEEF, 300, 300);
    let chunked = Host::new(second.plan, RATE).render(&input, &[], &cuts);
    assert_eq!(
        whole, chunked,
        "BlockCut feedback must be callback-size invariant"
    );
    assert!(whole.iter().flatten().all(|x| x.is_finite()));
    // At frame 0, input=1.0 -> out=1.0. After 64 frames (32 graph block cut + 32 internal min_cut), echo ~ 0.5!
    assert!((whole[0][0] - 1.0).abs() < 1e-5, "frame 0: {:?}", whole[0]);
    assert!(
        (whole[64][0] - 0.5).abs() < 1e-4,
        "frame 64: {:?}",
        whole[64]
    );
}

#[test]
fn sample_cut_feedback_loop_steps_per_sample_and_is_callback_invariant() {
    let reg = ModuleRegistry::builtin();
    let math = with(
        with(node(1, "purloom.audio-math"), "op", 0.0),
        "scale",
        0.5 + 1.0 / 32.0,
    );
    let mut fb = node(2, "purloom.feedback_delay");
    fb = with(fb, "mode", 0.0); // SampleCut (1-sample)
    fb = with(fb, "delay", 0.0);
    fb = with(fb, "gain", 0.75); // +0.5
    fb = with(fb, "dry_wet", 1.0);

    let graph = flat(
        vec![math, fb],
        vec![
            wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "a"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(2), "out"), (Some(1), "b"), 1.0),
            wire(4, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );

    let (first, second) = (
        GraphPlan::build(&graph, &reg, RATE),
        GraphPlan::build(&graph, &reg, RATE),
    );
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
    assert!(first.plan.summary().has_audio_rate_subgraphs);
    assert!(first
        .plan
        .summary()
        .feedback_pairs
        .iter()
        .any(|p| matches!(p.domain, FeedbackDomain::SampleCut { .. })));

    let mut input = vec![[0.0_f32; 2]; 128];
    input[0] = [1.0, 1.0];
    let whole = Host::new(first.plan, RATE).render(&input, &[], &[128]);
    let cuts = [1, 7, 13, 19, 25, 31, 32];
    let chunked = Host::new(second.plan, RATE).render(&input, &[], &cuts);
    assert_eq!(
        whole, chunked,
        "SampleCut feedback must be callback-size invariant"
    );
    // Sample 0 = 1.0, Sample 1 = 0.0, Sample 2 = 0.5 (1 internal sample + 1 graph sample cut), Sample 4 = 0.25!
    assert!((whole[0][0] - 1.0).abs() < 1e-5);
    assert!(whole[1][0].abs() < 1e-6);
    assert!((whole[2][0] - 0.5).abs() < 1e-5, "sample 2: {:?}", whole[2]);
    assert!(
        (whole[4][0] - 0.25).abs() < 1e-5,
        "sample 4: {:?}",
        whole[4]
    );
}

#[test]
fn hybrid_uncut_sub_cycle_inside_cut_scc_is_rejected_while_valid_cut_passes_check_connection() {
    let reg = ModuleRegistry::builtin();
    // Uncut sub-cycle 1 <-> 2 coupled with 2 -> 3 (feedback_delay) -> 1
    let graph = flat(
        vec![
            node(1, "purloom.audio-math"),
            node(2, "purloom.audio-math"),
            with(node(3, "purloom.feedback_delay"), "mode", 1.0),
        ],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "a"), 1.0),
            wire(2, (Some(2), "out"), (Some(1), "a"), 1.0),
            wire(3, (Some(2), "out"), (Some(3), "in"), 1.0),
            wire(4, (Some(3), "out"), (Some(1), "b"), 1.0),
            wire(5, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &reg, RATE);
    assert!(
        built
            .diagnostics
            .iter()
            .any(|d| matches!(d, GraphDiag::Cycle(ids) if ids.contains(&1) && ids.contains(&2))),
        "uncut sub-SCC must still emit GraphDiag::Cycle, got {:?}",
        built.diagnostics
    );

    // Verify check_connection allows a valid feedback_delay loop and rejects an uncut loop
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "FB".to_owned(),
                },
            )
            .unwrap()
            .created[0],
    );
    let suite = Suite {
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
        ..Default::default()
    };
    let suite_id = DeviceId(
        history
            .do_changes(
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
            .unwrap()
            .created[0],
    );
    let math_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("purloom.audio-math").unwrap(),
                    module_version: 1,
                    params: BTreeMap::new(),
                    inner: None,
                },
            )
            .unwrap()
            .created[0],
    );
    let fb_id = DeviceId(
        history
            .do_changes(
                &mut project,
                Command::AddNode {
                    owner: suite_id,
                    kind: ModuleKind::new("purloom.feedback_delay").unwrap(),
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
                owner: suite_id,
                from: End {
                    node: Some(math_id),
                    key: ParamKey::new("out").unwrap(),
                },
                to: End {
                    node: Some(fb_id),
                    key: ParamKey::new("in").unwrap(),
                },
                amount: 1.0,
            },
        )
        .unwrap();

    let proposed_valid = Wire {
        id: WireId(999),
        from: End {
            node: Some(fb_id),
            key: ParamKey::new("out").unwrap(),
        },
        to: End {
            node: Some(math_id),
            key: ParamKey::new("a").unwrap(),
        },
        amount: 1.0,
    };
    assert_eq!(
        check_connection(&project, &reg, suite_id, &proposed_valid),
        Ok(())
    );

    let proposed_uncut = Wire {
        id: WireId(1000),
        from: End {
            node: Some(math_id),
            key: ParamKey::new("out").unwrap(),
        },
        to: End {
            node: Some(math_id),
            key: ParamKey::new("b").unwrap(),
        },
        amount: 1.0,
    };
    assert!(matches!(
        check_connection(&project, &reg, suite_id, &proposed_uncut),
        Err(GraphDiag::Cycle(_))
    ));
}

#[test]
fn audio_rate_modulation_on_lowpass_cutoff_updates_per_sample_within_period() {
    let reg = ModuleRegistry::builtin();
    // Modulator osc (high frequency ~ 440 Hz, tune=+0) -> lowpass.cutoff (AudioRateMod)
    // Constant 1.0 -> lowpass.in -> ROOT_AUDIO_OUT
    let mod_osc = with(node(1, "purloom.osc"), "wave", 0.0); // sine at 440 Hz
    let lpf = with(with(node(2, "purloom.lowpass"), "cutoff", 0.3), "q", 0.8);
    // Input sine at 2000 Hz (pitch = 95.14 semitones -> tune/osc or audio-math constant)
    let carrier = with(node(3, "purloom.osc"), "tune", 1.0); // +24 semitones = 1760 Hz

    let graph = flat(
        vec![mod_osc, lpf, carrier],
        vec![
            wire(1, (Some(3), "out"), (Some(2), "in"), 1.0),
            wire(2, (Some(1), "out"), (Some(2), "cutoff"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let built = GraphPlan::build(&graph, &reg, RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    assert!(built.plan.summary().has_audio_rate_subgraphs);

    // Compare against unmodulated lowpass
    let unmod_graph = flat(
        vec![
            with(with(node(2, "purloom.lowpass"), "cutoff", 0.3), "q", 0.8),
            with(node(3, "purloom.osc"), "tune", 1.0),
        ],
        vec![
            wire(1, (Some(3), "out"), (Some(2), "in"), 1.0),
            wire(3, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let unmod_built = GraphPlan::build(&unmod_graph, &reg, RATE);
    assert!(!unmod_built.plan.summary().has_audio_rate_subgraphs);

    let out_mod = Host::new(built.plan, RATE).render(&silence(128), &[], &[128]);
    let out_unmod = Host::new(unmod_built.plan, RATE).render(&silence(128), &[], &[128]);

    // Modulation must differ inside the very first 32-frame block (not held constant across 32 frames)
    let first_block_diff = (1..32)
        .map(|i| (out_mod[i][0] - out_unmod[i][0]).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        first_block_diff > 1e-4,
        "expected audio-rate cutoff modulation within first 32 frames, max diff = {first_block_diff}"
    );

    // Also verify callback-size invariance for AudioRateMod graph
    let built_a = GraphPlan::build(&graph, &reg, RATE);
    let built_b = GraphPlan::build(&graph, &reg, RATE);
    let a = Host::new(built_a.plan, RATE).render(&silence(256), &[], &[256]);
    let b =
        Host::new(built_b.plan, RATE).render(&silence(256), &[], &random_sizes(0x1234, 256, 256));
    assert_eq!(a, b);
    let _ = noise(1, 1);
}

#[test]
fn audio_rate_fm_on_osc_pitch_modulates_within_first_period() {
    let reg = ModuleRegistry::builtin();
    let modulator = with(with(node(1, "purloom.osc"), "wave", 0.0), "tune", 1.0);
    let carrier = with(with(node(2, "purloom.osc"), "wave", 0.0), "tune", 1.0);

    let fm_graph = flat(
        vec![modulator.clone(), carrier.clone()],
        vec![
            wire(1, (Some(1), "out"), (Some(2), "pitch"), 1.0),
            wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
        ],
    );
    let plain_graph = flat(
        vec![carrier],
        vec![wire(2, (Some(2), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0)],
    );

    let fm_built = GraphPlan::build(&fm_graph, &reg, RATE);
    let plain_built = GraphPlan::build(&plain_graph, &reg, RATE);
    assert!(fm_built.plan.summary().has_audio_rate_subgraphs);

    let out_fm = Host::new(fm_built.plan, RATE).render(&silence(64), &[], &[64]);
    let out_plain = Host::new(plain_built.plan, RATE).render(&silence(64), &[], &[64]);

    let diff = (1..32)
        .map(|i| (out_fm[i][0] - out_plain[i][0]).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        diff > 1e-4,
        "expected per-sample FM modulation within first 32 frames, max diff = {diff}"
    );
}

#[test]
fn the_feedback_cut_cannot_switch_under_a_running_graph() {
    use purloom_engine::FlatKey;
    let reg = ModuleRegistry::builtin();
    for (mode, expected_echo) in [(1.0, 64), (0.0, 2)] {
        let math = with(
            with(node(1, "purloom.audio-math"), "op", 0.0),
            "scale",
            0.5 + 1.0 / 32.0,
        );
        let mut delay = with(node(2, "purloom.feedback_delay"), "mode", mode);
        delay = with(delay, "delay", 0.0);
        delay = with(delay, "gain", 0.75);
        let mut graph = flat(
            vec![math, delay],
            vec![
                wire(1, (ROOT, ROOT_AUDIO_IN), (Some(1), "a"), 1.0),
                wire(2, (Some(1), "out"), (Some(2), "in"), 1.0),
                wire(3, (Some(2), "out"), (Some(1), "b"), 1.0),
                wire(4, (Some(1), "out"), (ROOT, ROOT_AUDIO_OUT), 1.0),
            ],
        );
        graph.aliases.push((
            FlatKey {
                node: 42,
                key: "cut".into(),
            },
            FlatKey {
                node: 2,
                key: "mode".into(),
            },
        ));
        let built = GraphPlan::build(&graph, &reg, RATE);
        assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
        let map = &built.live.map;
        if let Some(slot) = map.slot(2, "mode") {
            built.live.bank.set(slot, 1.0 - mode as f32);
        }
        let impulse = 1_024;
        let mut input = vec![[0.0; 2]; impulse + 130];
        input[impulse] = [1.0; 2];
        let out = Host::new(built.plan, RATE).render(&input, &[], &[1024, 65, 65]);
        let first = out[impulse + 1..]
            .iter()
            .position(|frame| frame[0].abs() > 0.001)
            .map(|i| i + 1);
        assert_eq!(
            first,
            Some(expected_echo),
            "mode {mode} changed without recompilation"
        );
        assert!((out[impulse + expected_echo][0] - 0.5).abs() < 1e-5);
        assert!(map.slot(2, "mode").is_none() && map.slot(42, "cut").is_none());
        assert!(map.slot(2, "delay").is_some() && map.slot(2, "gain").is_some());
    }
}

#[test]
fn the_feedback_cut_is_structural_but_the_delay_still_accepts_modulation() {
    let registry = ModuleRegistry::builtin();
    let module = registry.module("purloom.feedback_delay", 1).unwrap();
    let params = &module.description.params;
    let cut = params.get("mode").unwrap();
    let time = params.get("delay").unwrap();
    assert!(!cut.spec().is_modulatable());
    assert!(!cut.is_live());
    assert!(time.spec().is_modulatable() && time.is_live());
}
