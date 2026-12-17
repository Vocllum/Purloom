mod alloc_common;
mod compile_common;

use alloc_common::heap_events_during;
use compile_common::{Studio, BUDGET};
use purloom_audio_io::StretchFailure;
use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, EdgeFadeMode, EdgeFades, LaneId, Tick, WarpPin,
    WarpStretchMode,
};
use purloom_engine::{
    compile_live, Compiled, DiagnosticKind, Engine, EngineConfig, ModuleRegistry, Severity, Subject,
};

const START: i64 = 48;

fn trial(mode: WarpStretchMode, length: i64, mix: ClipMixProps) -> (Studio, ClipId) {
    let mut s = Studio::new();
    s.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let track = s.track();
    let samples: Vec<_> = (0..4937_i32)
        .flat_map(|n| {
            let left = ((17 * n + 131) % 509 - 254) as f32 / 512.;
            let right = ((7 * n + 19) % 281 - 140) as f32 / 256.;
            [left, right]
        })
        .collect();
    let asset = s.float("take.wav", &samples, 2, 48000);
    let id = s.clip(track, asset, START, 137, 4800);
    let pins = [(137, 0), (1737, length / 2), (4937, length)]
        .map(|(source_frame, offset)| WarpPin {
            source_frame,
            song_tick: Tick(START + offset),
            locked: true,
        })
        .to_vec();
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec { mode, pins }),
    });
    s.run(Command::SetClipMixProps {
        clip: id,
        props: Some(mix),
    });
    (s, id)
}

fn select(s: &mut Studio, id: ClipId, ranges: &[(i64, i64)]) {
    let track = s.project.clips()[&id].track;
    let lane = LaneId(s.project.next_id());
    s.run(Command::AddTakeLane {
        track,
        name: "Take".into(),
    });
    s.run(Command::SetTakeLaneSourceClip {
        id: lane,
        source_clip: Some(id),
    });
    let active_ranges = ranges
        .iter()
        .map(|&(a, b)| (Tick(a + START), Tick(b + START), id))
        .collect();
    s.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges,
    });
}

fn plan(s: &Studio, rate: u32) -> Compiled {
    compile_live(
        &s.project,
        &mut s.store(BUDGET),
        &ModuleRegistry::builtin(),
        rate,
    )
    .unwrap()
}

fn render(s: &Studio, rate: u32, chunk: usize, end: usize) -> Vec<f32> {
    let c = plan(s, rate);
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), c.plan).unwrap();
    engine.play().unwrap();
    let mut samples = vec![f32::NAN; 2 * end];
    for buf in samples.chunks_mut(chunk * 2) {
        assert_eq!(heap_events_during(|| processor.process(buf)), 0);
    }
    assert!(samples.iter().all(|s| s.is_finite()));
    samples
}

#[test]
fn comp_plays_the_same_warped_samples_as_the_full_take_including_the_stretched_tail() {
    use WarpStretchMode::*;
    for mode in [RePitch, Uniform, Beats, Texture, Monophonic, Polyphonic] {
        for (rate, length, looped) in [(48000, 384, false), (44100, 144, true), (96000, 384, true)]
        {
            let mix = ClipMixProps {
                gain_db: -2.25,
                reverse: looped,
                pitch_semitones: if looped { 2.3 } else { 0. },
                loop_enabled: looped,
                loop_length_ticks: looped.then_some(Tick(5)),
                ..Default::default()
            };
            let (mut s, id) = trial(mode, length, mix);
            let view = s.project.tempo_map().at_rate(rate).unwrap();
            let frame = |t: i64| view.frame_at(Tick(START + t)) as usize;
            let end = frame(length + 20);
            let full = render(&s, rate, 211, end);
            let ranges = [(24, 72), (length - 48, length)];
            select(&mut s, id, &ranges);
            let mut expected = vec![0.; 2 * end];
            for (a, b) in ranges {
                let region = 2 * frame(a)..2 * frame(b);
                if mode == RePitch && !looped {
                    assert!(full[region.clone()].iter().any(|v| v.abs() > 0.01));
                }
                expected[region.clone()].copy_from_slice(&full[region]);
            }
            assert!(expected.iter().any(|v| v.abs() > 0.01), "{mode:?} @ {rate}");
            let result = render(&s, rate, 37, end);
            let first = expected
                .iter()
                .zip(&result)
                .position(|(a, b)| a.to_bits() != b.to_bits());
            assert_eq!(first, None, "{mode:?} {rate} Hz");
        }
    }
}

#[test]
fn on_demand_fades_can_safely_test_the_selected_tail_beyond_the_end_of_the_decoded_source() {
    let (mut s, id) = trial(WarpStretchMode::RePitch, 384, ClipMixProps::default());
    s.run(Command::SetEdgeFades(EdgeFades {
        mode: EdgeFadeMode::OnDemand,
        length_us: 4_000,
    }));
    let full = render(&s, 48000, 211, 12_000);
    select(&mut s, id, &[(240, 360)]);
    let actual = render(&s, 48000, 17, 12_000);
    let start = (START as usize + 240) * 25 * 2;
    let end = (START as usize + 360) * 25 * 2;
    let inner = start + 384..end - 384;
    assert!(full[inner.clone()].iter().any(|v| v.abs() > 0.01));
    assert_eq!(actual[inner.clone()], full[inner]);
    assert!(actual[..start]
        .iter()
        .chain(&actual[end..])
        .all(|&v| v == 0.));
}

#[test]
fn oversized_take_has_one_error_even_for_disjoint_picks_and_never_plays_the_dry_signal() {
    let (mut s, id) = trial(WarpStretchMode::RePitch, 300_000, ClipMixProps::default());
    select(&mut s, id, &[(0, 16), (32, 64), (299_920, 300_000)]);
    let c = plan(&s, 48000);
    assert!(c.plan.buses()[0].clips.is_empty());
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    let d = &c.diagnostics[0];
    assert_eq!(d.subject, Subject::Clip(id));
    assert_eq!(d.kind.severity(), Severity::Error);
    assert!(matches!(
        d.kind,
        DiagnosticKind::Stretch(StretchFailure::PcmBudget { .. })
    ));
}

#[test]
fn preparing_a_take_cannot_bypass_the_effects_or_consume_their_reported_graph_budget() {
    use purloom_engine::{compile_track, prepare_assets, Budget, MAX_PLAN_BYTES};
    let (mut s, id) = trial(WarpStretchMode::RePitch, 192, ClipMixProps::default());
    select(&mut s, id, &[(24, 72), (120, 192)]);
    let track = s.project.clips()[&id].track;
    let mut store = s.store(BUDGET);
    prepare_assets(&s.project, &mut store, 48_000).unwrap();
    let registry = ModuleRegistry::builtin();
    let mut full = Budget::new();
    let no_sends = compile_track(&s.project, &store, &registry, 48_000, track, &mut full).unwrap();
    assert!(no_sends.diagnostics.is_empty());
    assert_eq!(full, Budget::remaining(no_sends.cost));
    s.device(track, "purloom.gain", 1, true, &[("gain_db", 19.0 / 24.0)]);
    let reference = compile_track(
        &s.project,
        &store,
        &registry,
        48_000,
        track,
        &mut Budget::new(),
    )
    .unwrap();
    assert!(reference.cost > 0 && reference.bus.graph.is_some());
    let mut exact = Budget::remaining(MAX_PLAN_BYTES - reference.cost);
    let built = compile_track(&s.project, &store, &registry, 48_000, track, &mut exact).unwrap();
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    assert_eq!(built.bus.clips.len(), 2);
    assert_eq!(built.cost, reference.cost);
    assert!(built.bus.graph.is_some());
    assert_eq!(exact, Budget::remaining(MAX_PLAN_BYTES));
}

#[test]
fn an_unpicked_take_does_not_take_the_only_decode_slot_from_the_selection() {
    for miss in [false, true] {
        let mut s = Studio::new();
        let track = s.track();
        let mut lanes = Vec::new();
        for (a, name) in [(0.25, "first.wav"), (0.7, "selected.wav")] {
            let asset = s.float(name, &[a; 4800], 1, 48000);
            let id = s.clip(track, asset, 0, 0, 4800);
            let lane = LaneId(s.project.next_id());
            s.run(Command::AddTakeLane {
                track,
                name: name.into(),
            });
            s.run(Command::SetTakeLaneSourceClip {
                id: lane,
                source_clip: Some(id),
            });
            lanes.push((lane, id));
        }
        let chosen = lanes[1].1;
        s.run(Command::SetClipWarpSpec {
            clip: chosen,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: Vec::new(),
            }),
        });
        s.run(Command::SetCompRegion {
            take_lane: lanes[0].0,
            active_ranges: if miss {
                vec![
                    (Tick(0), Tick(192), chosen),
                    (Tick(400), Tick(500), lanes[0].1),
                ]
            } else {
                vec![(Tick(0), Tick(192), chosen)]
            },
        });
        let c = compile_live(
            &s.project,
            &mut s.store(4800 * 4),
            &ModuleRegistry::builtin(),
            48000,
        )
        .unwrap();
        assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
        assert_eq!(c.plan.buses()[0].clips.len(), 1);
        assert_eq!(c.plan.buses()[0].clips[0].pcm.samples[800], 0.7);
    }
}

#[test]
fn long_and_missed_takes_do_not_silence_picks_by_analyzing_their_unused_tails() {
    for long_start in [0, 100] {
        let mut s = Studio::new();
        s.run(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            ..EdgeFades::LEGACY
        }));
        let track = s.track();
        let mut lanes = Vec::new();
        for (a, name, start, len) in [
            (0.25, "first.wav", long_start, 240_000),
            (0.5, "second.wav", 0, 4800),
        ] {
            let asset = s.float(name, &vec![a; len], 1, 48000);
            let id = s.clip(track, asset, start, 0, len as i64);
            let lane = LaneId(s.project.next_id());
            s.run(Command::AddTakeLane {
                track,
                name: name.into(),
            });
            s.run(Command::SetTakeLaneSourceClip {
                id: lane,
                source_clip: Some(id),
            });
            s.run(Command::SetClipWarpSpec {
                clip: id,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::Monophonic,
                    pins: Vec::new(),
                }),
            });
            lanes.push((lane, id));
        }
        s.run(Command::SetCompRegion {
            take_lane: lanes[0].0,
            active_ranges: vec![
                (Tick(0), Tick(40), lanes[0].1),
                (Tick(40), Tick(80), lanes[1].1),
            ],
        });
        let c = plan(&s, 48000);
        assert!(
            c.diagnostics.is_empty(),
            "{long_start}: {:?}",
            c.diagnostics
        );
        let clips = &c.plan.buses()[0].clips;
        assert_eq!(clips.len(), if long_start == 0 { 2 } else { 1 });
        assert!(clips.iter().all(|clip| clip.pcm.frames < 4800));
        let actual = render(&s, 48000, 127, 2311);
        assert!((actual[3000] - 0.5).abs() < 0.001, "{}", actual[3000]);
        assert_eq!(actual[1000], if long_start == 0 { 0.25 } else { 0. });
    }
}
fn seam_three(reject_first: bool) -> (Studio, ClipId, ClipId) {
    let mut s = Studio::new();
    let track = s.track();
    s.run(Command::SetEdgeFades(EdgeFades {
        mode: EdgeFadeMode::OnDemand,
        length_us: 4000,
    }));
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = true;
    flags.comp_settings.crossfade_ms = 20.;
    flags.comp_settings.curve = 0.;
    s.run(Command::SetProjectStudioFlags { flags });
    let mut ids = Vec::new();
    let mut lanes = Vec::new();
    for (name, amp, start, frames) in [
        ("first.wav", 0.25, 0, 260_000),
        ("middle.wav", 0.4, 0, 260_000),
        (
            "last.wav",
            0.7,
            if reject_first { 9952 } else { 0 },
            if reject_first { 1000 } else { 6000 },
        ),
    ] {
        let asset = s.float(name, &vec![amp; frames], 1, 48000);
        let id = s.clip(track, asset, start, 0, frames as i64);
        let lane = LaneId(s.project.next_id());
        s.run(Command::AddTakeLane {
            track,
            name: name.into(),
        });
        s.run(Command::SetTakeLaneSourceClip {
            id: lane,
            source_clip: Some(id),
        });
        ids.push(id);
        lanes.push(lane);
    }
    let (fail, mid, other) = (ids[0], ids[1], ids[2]);
    s.run(Command::SetClipWarpSpec {
        clip: fail,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::Monophonic,
            pins: Vec::new(),
        }),
    });
    let pins = if reject_first {
        [(0, 9952), (1000, 10080)]
            .map(|(source_frame, t)| WarpPin {
                source_frame,
                song_tick: Tick(t),
                locked: true,
            })
            .to_vec()
    } else {
        Vec::new()
    };
    s.run(Command::SetClipWarpSpec {
        clip: other,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins,
        }),
    });
    let active_ranges = if reject_first {
        vec![
            (Tick(0), Tick(10000), fail),
            (Tick(10000), Tick(10024), mid),
            (Tick(10024), Tick(10060), other),
        ]
    } else {
        vec![
            (Tick(0), Tick(40), other),
            (Tick(40), Tick(64), mid),
            (Tick(64), Tick(10000), fail),
        ]
    };
    s.run(Command::SetCompRegion {
        take_lane: lanes[0],
        active_ranges,
    });
    (s, fail, other)
}

#[test]
fn a_failed_take_can_bring_another_warp_into_the_offline_window() {
    use purloom_engine::{compile_offline_mix_with_take_context, prepare_assets, OfflineTakeEnd};
    let (s, fail, _) = seam_three(true);
    let mut store = s.store(BUDGET);
    let p = &s.project;
    prepare_assets(p, &mut store, 48000).unwrap();
    let (c, _) = compile_offline_mix_with_take_context(
        p,
        &store,
        &ModuleRegistry::builtin(),
        48000,
        vec![],
        None,
        Some(OfflineTakeEnd {
            timing: p,
            frame: 250200,
        }),
    )
    .unwrap();
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    assert_eq!(c.diagnostics[0].subject, Subject::Clip(fail));
    let clips = &c.plan.buses()[0].clips;
    assert_eq!(clips.len(), 2);
    assert_eq!(clips[1].start, 250120);
    assert_eq!(clips[1].pcm_start, 1320);
    assert!(clips[1].pcm.available_frames() >= clips[1].pcm_start + clips[1].frames);
    assert_eq!(clips[1].pcm.samples[2640], 0.7);
}

#[test]
fn rejecting_one_neighbor_leaves_the_opposite_warp_handle_intact() {
    let (mut s, fail, _) = seam_three(false);
    let actual = plan(&s, 48000);
    assert_eq!(actual.diagnostics.len(), 1, "{:?}", actual.diagnostics);
    assert_eq!(actual.diagnostics[0].subject, Subject::Clip(fail));
    s.run(Command::SetClipMixProps {
        clip: fail,
        props: Some(ClipMixProps {
            muted: true,
            ..Default::default()
        }),
    });
    let expected = plan(&s, 48000);
    let geometry = |c: &Compiled| {
        c.plan.buses()[0]
            .clips
            .iter()
            .map(|c| (c.start, c.frames, c.fade_in, c.fade_out))
            .collect::<Vec<_>>()
    };
    assert_eq!(geometry(&expected)[0].1, 1480);
    assert_eq!(geometry(&actual), geometry(&expected));
}

#[test]
fn offline_only_analyzes_the_requested_prefix_and_its_fades() {
    use purloom_engine::{compile_offline_mix_with_take_context, prepare_assets, OfflineTakeEnd};
    for long in [false, true] {
        let (mut s, id) = if !long {
            let mut s = Studio::new();
            let track = s.track();
            let asset = s.float("long.wav", &vec![0.25; 260_000], 1, 48000);
            let id = s.clip(track, asset, START, 0, 260000);
            s.run(Command::SetClipWarpSpec {
                clip: id,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::Monophonic,
                    pins: Vec::new(),
                }),
            });
            (s, id)
        } else {
            trial(WarpStretchMode::RePitch, 300000, ClipMixProps::default())
        };
        select(&mut s, id, &[(0, if long { 300000 } else { 10000 })]);
        s.run(Command::SetEdgeFades(EdgeFades {
            mode: EdgeFadeMode::OnDemand,
            length_us: 4000,
        }));
        let mut store = s.store(BUDGET);
        let p = &s.project;
        prepare_assets(p, &mut store, 48000).unwrap();
        let (c, _) = compile_offline_mix_with_take_context(
            p,
            &store,
            &ModuleRegistry::builtin(),
            48000,
            vec![],
            None,
            Some(OfflineTakeEnd {
                timing: p,
                frame: 2200,
            }),
        )
        .unwrap();
        assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
        let clip = &c.plan.buses()[0].clips[0];
        assert_eq!(clip.start, 1200);
        assert!(clip.pcm.available_frames() >= 1000 && clip.pcm.available_frames() < 4000);
        assert!(clip.pcm.samples[1200].abs() > 0.001);
    }
}

#[test]
fn an_overlong_selection_still_precedes_unpicked_media_for_a_short_print() {
    use purloom_engine::{compile_offline_mix_with_take_context, prepare_assets, OfflineTakeEnd};
    let mut s = Studio::new();
    let track = s.track();
    let mut last = None;
    for (name, amp) in [("idle.wav", 0.25), ("selected.wav", 0.7)] {
        let asset = s.float(name, &[amp; 4800], 1, 48000);
        let id = s.clip(track, asset, 0, 0, 4800);
        let lane = LaneId(s.project.next_id());
        s.run(Command::AddTakeLane {
            track,
            name: name.into(),
        });
        s.run(Command::SetTakeLaneSourceClip {
            id: lane,
            source_clip: Some(id),
        });
        last = Some((lane, id));
    }
    let (lane, id) = last.unwrap();
    let pins = [(0, 0), (4800, 300000)]
        .map(|(source_frame, t)| WarpPin {
            source_frame,
            song_tick: Tick(t),
            locked: true,
        })
        .to_vec();
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins,
        }),
    });
    s.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![(Tick(0), Tick(300000), id)],
    });
    let mut store = s.store(4800 * 4);
    let p = &s.project;
    prepare_assets(p, &mut store, 48000).unwrap();
    let (c, _) = compile_offline_mix_with_take_context(
        p,
        &store,
        &ModuleRegistry::builtin(),
        48000,
        vec![],
        None,
        Some(OfflineTakeEnd {
            timing: p,
            frame: 1000,
        }),
    )
    .unwrap();
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    let clip = &c.plan.buses()[0].clips[0];
    assert_eq!(clip.pcm.samples[1000], 0.7);
}

#[test]
fn a_handle_must_not_evict_a_selection_that_fits_the_pcm_limit() {
    let (mut s, id) = trial(WarpStretchMode::RePitch, 251780, ClipMixProps::default());
    let track = s.project.clips()[&id].track;
    let split = 251658;
    select(&mut s, id, &[(0, split)]);
    let asset = s.float("other.wav", &[0.25; 4800], 1, 48000);
    let other = s.clip(track, asset, START + split - 20, 0, 4800);
    select(&mut s, other, &[(split, split + 40)]);
    let c = plan(&s, 48000);
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    let clips = &c.plan.buses()[0].clips;
    assert_eq!(clips.len(), 2);
    assert!(clips[0].frames >= split as u64 * 25);
    assert!(clips[0].frames <= (48u64 << 20) / 8);
    assert!(clips[0].pcm.available_frames() >= clips[0].frames);
    assert_eq!(clips[0].fade_out, clips[1].fade_in);
    assert_eq!(
        clips[0].end() - clips[1].start,
        i64::from(clips[0].fade_out)
    );
}

#[test]
fn an_unrenderable_warp_cannot_exhaust_a_later_ordinary_stretch() {
    let (mut s, failed, _) = seam_three(true);
    let track = s.track();
    let asset = s.float("ordinary.wav", &[0.3; 4800], 1, 48000);
    let ordinary = s.clip(track, asset, 0, 0, 4800);
    s.run(Command::SetClipStretch {
        id: ordinary,
        length: Some(Tick(240)),
    });
    let c = plan(&s, 48000);
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    assert_eq!(c.diagnostics[0].subject, Subject::Clip(failed));
    let clips = &c.plan.buses()[1].clips;
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].frames, 6000);
    assert!((clips[0].pcm.samples[2100] - 0.3).abs() < 0.001);
}

#[test]
fn a_lone_take_does_not_need_any_crossfade_handles_after_the_print() {
    use purloom_engine::{compile_offline_mix_with_take_context, prepare_assets, OfflineTakeEnd};
    let mut s = Studio::new();
    s.run(Command::SetEdgeFades(EdgeFades {
        mode: EdgeFadeMode::OnDemand,
        length_us: 0,
    }));
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = true;
    flags.comp_settings.crossfade_ms = 500.;
    s.run(Command::SetProjectStudioFlags { flags });
    let track = s.track();
    let asset = s.float("lone.wav", &vec![0.25; 500000], 1, 192000);
    let id = s.clip(track, asset, 0, 0, 500000);
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::Monophonic,
            pins: Vec::new(),
        }),
    });
    select(&mut s, id, &[(-START, 2000 - START)]);
    let p = &s.project;
    let mut store = s.store(BUDGET);
    prepare_assets(p, &mut store, 192000).unwrap();
    let (c, _) = compile_offline_mix_with_take_context(
        p,
        &store,
        &ModuleRegistry::builtin(),
        192000,
        vec![],
        None,
        Some(OfflineTakeEnd {
            timing: p,
            frame: 1000,
        }),
    )
    .unwrap();
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    let clip = &c.plan.buses()[0].clips[0];
    assert_eq!(clip.frames, 1000);
    assert_eq!(clip.pcm.available_frames(), 1000);
    assert_eq!(clip.pcm.samples[1000], 0.25);
}

#[test]
fn a_discarded_layer_cannot_spend_an_ordinary_stretches_budget() {
    use purloom_engine::MAX_OVERLAP;
    let mut s = Studio::new();
    let track = s.track();
    let sample = s.float("pulse.wav", &[0.12; 1000], 1, 8000);
    for _ in 0..MAX_OVERLAP {
        s.clip(track, sample, 0, 0, 1000);
    }
    let asset = s.float("crowded.wav", &vec![0.7; 336000 * 2], 2, 8000);
    let excess = s.clip(track, asset, 0, 0, 336000);
    s.run(Command::SetClipStretch {
        id: excess,
        length: Some(Tick(115200)),
    });
    let keys = s.track();
    let asset = s.float("keys.wav", &[0.25; 16000], 2, 8000);
    let wanted = s.clip(keys, asset, 0, 0, 8000);
    s.run(Command::SetClipStretch {
        id: wanted,
        length: Some(Tick(2880)),
    });
    let baseline = plan(&s, 8000);
    assert_eq!(
        baseline.plan.buses()[1].clips.len(),
        1,
        "{:?}",
        baseline.diagnostics
    );
    let comp = s.track();
    let id = s.clip(comp, sample, START, 0, 1000);
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: vec![],
        }),
    });
    select(&mut s, id, &[(0, 160)]);
    let actual = plan(&s, 8000);
    assert_eq!(actual.diagnostics, baseline.diagnostics);
    assert_eq!(actual.plan.buses()[1].clips.len(), 1);
    assert_eq!(
        actual.plan.buses()[1].clips[0].pcm.samples,
        baseline.plan.buses()[1].clips[0].pcm.samples
    );
    assert_eq!(actual.plan.buses()[2].clips.len(), 1);
}

#[test]
fn reserving_for_takes_does_not_reorder_ordinary_clips_before_a_swipe() {
    let mut s = Studio::new();
    let track = s.track();
    let long = s.float("earlier.wav", &vec![0.2; 336000 * 2], 2, 8000);
    let first = s.clip(track, long, 0, 0, 336000);
    s.run(Command::SetClipStretch {
        id: first,
        length: Some(Tick(115200)),
    });
    select(&mut s, first, &[(115000 - START, 115200 - START)]);
    let asset = s.float("keys.wav", &[0.4; 16000], 2, 8000);
    let wanted = s.clip(track, asset, 5000, 0, 8000);
    s.run(Command::SetClipStretch {
        id: wanted,
        length: Some(Tick(2880)),
    });
    let baseline = plan(&s, 8000);
    assert_eq!(baseline.diagnostics.len(), 1);
    assert_eq!(baseline.diagnostics[0].subject, Subject::Clip(first));
    assert_eq!(baseline.plan.buses()[0].clips.len(), 1);
    let other = s.track();
    let id = s.clip(other, asset, START, 0, 1000);
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: vec![],
        }),
    });
    select(&mut s, id, &[(0, 160)]);
    let actual = plan(&s, 8000);
    assert_eq!(actual.diagnostics, baseline.diagnostics);
    assert_eq!(actual.plan.buses()[0].clips.len(), 1);
    assert_eq!(
        actual.plan.buses()[0].clips[0].start,
        baseline.plan.buses()[0].clips[0].start
    );
}

#[path = "comp_warp/admission.rs"]
mod admission;

#[path = "comp_warp/admission60.rs"]
mod admission60;
