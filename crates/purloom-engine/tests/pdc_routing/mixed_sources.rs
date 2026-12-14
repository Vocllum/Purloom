use super::*;

#[test]
fn mixed_group_own_clip_reaches_the_delayed_child_on_the_same_frame() {
    let mut studio = compile_common::Studio::new();
    let group = studio.track();
    let child = studio.track();
    studio.run(Command::SetTrackKind {
        id: group,
        kind: TrackKind::Group,
    });
    studio.run(Command::SetTrackParent {
        id: child,
        parent: Some(group),
    });
    for (id, file, hit) in [
        (group, "group.wav", [0.125, 0.25]),
        (child, "child.wav", [0.5, -0.125]),
    ] {
        let mut audio = vec![0.0; 2 * 1024];
        audio[..2].copy_from_slice(&hit);
        let asset = studio.float(file, &audio, 2, RATE);
        studio.clip(id, asset, 0, 0, 1024);
    }
    studio.device(child, "test.lat256", 1, true, &[]);
    let mut store = studio.store(DEFAULT_BUDGET_BYTES);
    let compiled = compile_common::build_with(&studio.project, &mut store, &pdc_registry(), RATE);
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, 256);
    let pcm = render_offline(EngineConfig::new(RATE), compiled.plan, 1024).unwrap();
    let hits: Vec<_> = pcm
        .chunks_exact(2)
        .enumerate()
        .filter(|(_, lr)| lr.iter().any(|s| !s.is_finite() || s.abs() > 1e-6))
        .collect();
    assert_eq!(
        hits.len(),
        1,
        "group and child must arrive together: {hits:?}"
    );
    assert_eq!(hits[0].0, 256);
    assert!(
        (hits[0].1[0] - 0.625).abs() < 1e-6 && (hits[0].1[1] - 0.125).abs() < 1e-6,
        "lost or duplicated contribution: {hits:?}"
    );
}

fn check_mixed_group_downstream(tap: Option<SendTap>, q: usize, master_hit: [f32; 2]) {
    use purloom_core::{CueRouting, EdgeFades};
    use purloom_engine::{compile_live, host_pair, CueMix, DeviceFormat, ManualClock, PumpConfig};
    use std::sync::Arc;

    fn impulse(studio: &mut compile_common::Studio, id: TrackId, file: &str, hit: [f32; 2]) {
        let mut pcm = vec![0.0; 2 * 1024];
        pcm[..2].copy_from_slice(&hit);
        let asset = studio.float(file, &pcm, 2, RATE);
        studio.clip(id, asset, 0, 0, 1024);
    }

    let mut studio = compile_common::Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let master = studio.track();
    let group = studio.track();
    let child = studio.track();
    studio.run(Command::SetTrackKind {
        id: master,
        kind: TrackKind::Master,
    });
    studio.run(Command::SetTrackKind {
        id: group,
        kind: TrackKind::Group,
    });
    studio.run(Command::SetTrackParent {
        id: child,
        parent: Some(group),
    });
    impulse(&mut studio, child, "child.wav", [0.5, 0.0]);
    impulse(&mut studio, group, "group.wav", [0.0, 0.25]);
    studio.device(child, "test.lat256", 1, true, &[]);
    studio.device(group, "test.lat64", 1, true, &[]);
    studio.device(master, "test.lat128", 1, true, &[]);
    studio.mix(group, 0.5, 0.0, false, false);
    if let Some(tap) = tap {
        let ret = studio.track();
        studio.run(Command::SetTrackKind {
            id: ret,
            kind: TrackKind::Return,
        });
        impulse(&mut studio, ret, "return.wav", [-0.0625, 0.125]);
        studio.device(ret, "test.lat64", 1, true, &[]);
        studio.run(Command::SetTrackSends {
            id: group,
            sends: vec![SendSpec {
                target: ret,
                gain: 0.5,
                tap,
                enabled: true,
            }],
        });
    }
    studio.run(Command::SetCueRouting {
        cue: CueRouting {
            cued_tracks: [group].into(),
            ..CueRouting::default()
        },
    });
    let mut store = studio.store(DEFAULT_BUDGET_BYTES);
    let plan = compile_live(&studio.project, &mut store, &pdc_registry(), RATE)
        .unwrap()
        .plan;
    assert_eq!(plan.delay_plan().total_latency_frames, q as u32);
    let (mut ctl, mut pump) = host_pair(
        EngineConfig::new(RATE).with_dag_workers(2),
        PumpConfig {
            stage_frames: 37,
            declick: false,
            ..PumpConfig::new(DeviceFormat::F32, 4)
        },
        plan,
        Arc::new(ManualClock::new(0)),
    )
    .unwrap();
    ctl.set_cue_mix(CueMix {
        output_pair: Some(1),
        ..CueMix::default()
    });
    ctl.play().unwrap();
    let mut out = vec![f32::NAN; 4 * 1024];
    for chunk in out.chunks_mut(4 * 103) {
        pump.render(chunk);
        assert!(!ctl.poll().faulted);
    }
    // Group-only cue: both channels, group gain once, no return. Its tap at
    // 256+64 must still wait for the remaining 128 (or 64+128) frames.
    for (i, quad) in out.chunks_exact(4).enumerate() {
        let want = if i == q {
            [master_hit[0], master_hit[1], 0.25, 0.125]
        } else {
            [0.0; 4]
        };
        assert!(
            quad.iter().zip(want).all(|(got, v)| (got - v).abs() < 1e-6),
            "{tap:?}, frame {i}, master/cue {quad:?}, expected {want:?}"
        );
    }
}

#[test]
fn mixed_group_own_clip_keeps_downstream_master_delay_on_cue() {
    check_mixed_group_downstream(None, 448, [0.25, 0.125]);
}

#[test]
fn mixed_group_own_clip_meets_return_material_for_both_send_taps() {
    // Group direct + return local + 0.5 * (pre or post group).
    check_mixed_group_downstream(Some(SendTap::PreFader), 512, [0.4375, 0.375]);
    check_mixed_group_downstream(Some(SendTap::PostFader), 512, [0.3125, 0.3125]);
}

fn check_live_launcher_bus_pdc(kind: TrackKind) {
    use purloom_core::{CueRouting, EdgeFades, LauncherClip, LauncherSlot};
    use purloom_engine::{
        compile_live, host_pair, CueMix, DeviceFormat, LauncherAction, LauncherSource, ManualClock,
        PumpConfig,
    };
    use std::sync::Arc;

    const FRAMES: usize = 1_200;
    const HIT: usize = 93;
    const Q: usize = 256 + 64;
    let mut studio = compile_common::Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let input = studio.track();
    let bus = TrackId(studio.project.next_id());
    studio.run(Command::AddTrackWithKind {
        name: "Launcher bus".into(),
        kind,
        parent_group: None,
    });
    let (master_l, cue_l) = match kind {
        TrackKind::Group => {
            studio.run(Command::SetTrackParent {
                id: input,
                parent: Some(bus),
            });
            (0.25, 0.25)
        }
        TrackKind::Return => {
            studio.run(Command::SetTrackSends {
                id: input,
                sends: vec![SendSpec {
                    target: bus,
                    gain: 0.5,
                    tap: SendTap::PostFader,
                    enabled: true,
                }],
            });
            (0.375, 0.125)
        }
        _ => unreachable!(),
    };
    studio.device(input, "test.lat256", 1, true, &[]);
    studio.device(bus, "test.lat64", 1, true, &[]);
    let mut incoming = vec![0.0; 2 * FRAMES];
    incoming[2 * HIT] = 0.25;
    let input_asset = studio.float("incoming-left.wav", &incoming, 2, RATE);
    studio.clip(input, input_asset, 0, 0, FRAMES as i64);

    let mut local = vec![0.0; 2 * FRAMES];
    local[2 * HIT + 1] = 0.5;
    let asset = studio.float("slot-right.wav", &local, 2, RATE);
    let source = studio.clip(input, asset, 960, 0, FRAMES as i64);
    let slot = LauncherSlot {
        track: bus,
        scene: 5,
    };
    studio.run(Command::CopyToLauncher { clip: source, slot });
    studio.run(Command::RemoveClip { id: source });
    let LauncherClip::Audio(audio) = &studio.project.launcher_slots()[&slot] else {
        panic!("expected audio slot");
    };
    assert_eq!(audio.asset, asset);
    let clip = audio.id;
    studio.run(Command::SetCueRouting {
        cue: CueRouting {
            cued_tracks: [bus].into(),
            ..CueRouting::default()
        },
    });
    let compiled = compile_live(
        &studio.project,
        &mut studio.store(DEFAULT_BUDGET_BYTES),
        &pdc_registry(),
        RATE,
    )
    .unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert_eq!(compiled.plan.delay_plan().total_latency_frames, Q as u32);
    let receiver = compiled
        .plan
        .buses()
        .iter()
        .find(|b| b.id == bus.0)
        .unwrap();
    assert!(receiver.clips.is_empty());
    let report = Arc::clone(receiver.launcher_report().unwrap());
    let (mut control, mut pump) = host_pair(
        EngineConfig::new(RATE),
        PumpConfig {
            stage_frames: 113,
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
    control
        .launch_from(0, LauncherAction::Clip { slot, clip })
        .unwrap();
    let mut pcm = vec![f32::NAN; 4 * FRAMES];
    for chunk in pcm.chunks_mut(4 * 257) {
        pump.render(chunk);
        assert!(!control.poll().faulted);
    }
    assert_eq!(report.state().source, LauncherSource::Clip(slot.scene));
    for (frame, actual) in pcm.chunks_exact(4).enumerate() {
        let expected = if frame == HIT + Q {
            [master_l, 0.5, cue_l, 0.5]
        } else {
            [0.0; 4]
        };
        assert!(
            actual
                .iter()
                .zip(expected)
                .all(|(x, y)| (x - y).abs() < 1e-6),
            "{kind:?} frame {frame}: {actual:?}, expected {expected:?}"
        );
    }
}

#[test]
fn live_launcher_bus_pdc_group_audio_slot_meets_delayed_child() {
    check_live_launcher_bus_pdc(TrackKind::Group);
}

#[test]
fn live_launcher_bus_pdc_return_audio_slot_meets_delayed_send() {
    check_live_launcher_bus_pdc(TrackKind::Return);
}

fn check_graph_fader(group_lane: bool, delayed_group: bool) {
    use purloom_core::{EdgeFades, LanePoint, Shape, Target, Tick};
    use purloom_engine::{compile_live, host_pair, DeviceFormat, ManualClock, PumpConfig};
    use std::sync::Arc;

    const N: usize = 2048;
    let mut studio = compile_common::Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let child = studio.track();
    let group = studio.track();
    studio.run(Command::SetTrackKind {
        id: group,
        kind: TrackKind::Group,
    });
    studio.run(Command::SetTrackParent {
        id: child,
        parent: Some(group),
    });
    let asset = studio.float("gain.wav", &[0.5, -0.25].repeat(N * 2), 2, RATE);
    studio.clip(child, asset, 0, 0, (N * 2) as i64);
    let point = |t, value, shape| LanePoint {
        tick: Tick(t),
        value,
        shape,
    };
    studio.run(Command::AddLane {
        target: Target::Gain(if group_lane { group } else { child }),
        points: vec![
            point(0, 0.25, Shape::Hold),
            point(29, 1.0, Shape::Linear),
            point(61, 0.5, Shape::Hold),
        ],
    });

    let render = |s: &compile_common::Studio, q: usize| {
        let mut store = s.store(compile_common::BUDGET);
        let built = compile_live(&s.project, &mut store, &pdc_registry(), RATE).unwrap();
        assert_eq!(built.plan.delay_plan().total_latency_frames, q as u32);
        let config = PumpConfig {
            stage_frames: 89,
            declick: false,
            ..PumpConfig::new(DeviceFormat::F32, 2)
        };
        let (mut control, mut pump) = host_pair(
            EngineConfig::new(RATE),
            config,
            built.plan,
            Arc::new(ManualClock::new(0)),
        )
        .unwrap();
        control.play().unwrap();
        let mut pcm = vec![f32::NAN; 2 * (N + q)];
        for chunk in pcm.chunks_mut(2 * 193) {
            pump.render(chunk);
            assert!(!control.poll().faulted);
        }
        pcm
    };
    let reference = render(&studio, 0);
    assert!((reference[2 * 100] - 0.125).abs() < 1e-6);
    assert!(reference[2 * 800] > 0.45);
    assert!((reference[2 * 1800] - 0.25).abs() < 1e-6);

    studio.device(child, "test.lat256", 1, true, &[]);
    let q = if delayed_group {
        studio.device(group, "test.lat64", 1, true, &[]);
        320
    } else {
        256
    };
    let delayed = render(&studio, q);
    assert!(delayed[..2 * q].iter().all(|v| *v == 0.0));
    for (i, (&got, want)) in delayed[2 * q..].iter().zip(reference).enumerate() {
        assert!(
            (got - want).abs() < 1e-6,
            "Q={q} source frame {} channel {}: {got} vs {want}",
            i / 2,
            i % 2
        );
    }
}

#[test]
fn graph_fader_on_child_follows_its_insert_not_the_group_insert() {
    check_graph_fader(false, true);
}

#[test]
fn graph_fader_on_group_follows_delayed_input_without_a_hosted_plugin() {
    check_graph_fader(true, false);
}

#[test]
fn graph_fader_on_group_follows_delayed_input_and_its_own_insert() {
    check_graph_fader(true, true);
}
