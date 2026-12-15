mod alloc_common;
mod compile_common;

use std::sync::Arc;

use alloc_common::heap_events_during;
use compile_common::{build, build_faded, channel, constant_stereo, samples, Studio, BUDGET};
use purloom_audio_io::AssetStore;
use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, EdgeFadeMode, EdgeFades, LaneId, LauncherSlot,
    Tick, WarpPin, WarpStretchMode,
};
use purloom_engine::{
    compile_live, DiagnosticKind, Engine, EngineConfig, LaunchTiming, LauncherAction,
    LauncherSource, ModuleRegistry, Processor, RenderPlan,
};

const RATE: u32 = 48_000;

fn mix(studio: &mut Studio, clip: ClipId, props: ClipMixProps) {
    studio.run(Command::SetClipMixProps {
        clip,
        props: Some(props),
    });
}

fn mute(studio: &mut Studio, clip: ClipId) {
    mix(
        studio,
        clip,
        ClipMixProps {
            muted: true,
            ..Default::default()
        },
    );
}

#[test]
fn muting_a_middle_source_slice_does_not_merge_it_or_silence_overlaps() {
    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 2_000,
        mode: EdgeFadeMode::OnDemand,
    }));
    let track = studio.track();
    let signal = [[0.25; 1_000], [0.5; 1_000], [0.75; 1_000]].concat();
    let asset = studio.float("contiguous.wav", &signal, 1, RATE);
    let overlap = studio.float("overlap.wav", &[0.125; 1_000], 1, RATE);
    studio.clip(track, asset, 0, 0, 1_000);
    let middle = studio.clip(track, asset, 40, 1_000, 1_000);
    studio.clip(track, asset, 80, 2_000, 1_000);
    studio.clip(track, overlap, 40, 0, 1_000);
    let clip_end = studio.project.clip_end(middle);
    mute(&mut studio, middle);
    let compiled = build_faded(&studio.project, &mut studio.store(BUDGET), RATE);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let heard = channel(&samples(compiled, RATE, 0, 3_000, 257), 0);
    assert_eq!(
        [heard[500], heard[1_500], heard[2_500]],
        [0.25, 0.125, 0.75]
    );
    assert_eq!(studio.project.clip_end(middle), clip_end);
    assert_eq!(studio.project.clips()[&middle].asset, asset);
    assert_eq!(studio.project.clips()[&middle].source_offset, 1_000);
}

#[test]
fn a_muted_clip_spends_neither_an_overlap_layer_nor_asset_residency() {
    let mut studio = Studio::new();
    let track = studio.track();
    let inactive = studio.float("inactive.wav", &[0.25; 1_000], 1, RATE);
    let active = studio.float("active.wav", &[0.03125; 1_000], 1, RATE);
    for _ in 0..16 {
        studio.clip(track, active, 0, 0, 1_000);
    }
    let mut expected = studio.store(BUDGET);
    let _ = build(&studio.project, &mut expected, RATE);
    let inactive_clip = studio.clip(track, inactive, 0, 0, 1_000);
    mute(&mut studio, inactive_clip);
    let mut actual = studio.store(BUDGET);
    let compiled = build(&studio.project, &mut actual, RATE);
    assert!(compiled
        .diagnostics
        .iter()
        .all(|diag| diag.kind != DiagnosticKind::OverlapDepthExceeded));
    assert_eq!(actual.resident_bytes(), expected.resident_bytes());
    let heard = channel(&samples(compiled, RATE, 0, 1_000, 113), 0);
    assert!(heard.iter().all(|sample| *sample == 0.5));
    assert!(studio.project.assets().contains_key(&inactive));
}

fn comp_fixture() -> (Studio, ClipId) {
    let mut studio = Studio::new();
    let track = studio.track();
    let mut picks = Vec::new();
    for (n, value) in [0.25, 0.5, 0.75].into_iter().enumerate() {
        let asset = studio.float(&format!("take-{n}.wav"), &[value; 3_000], 1, RATE);
        let clip = studio.clip(track, asset, 0, 0, 3_000);
        let lane = LaneId(studio.project.next_id());
        studio.run(Command::AddTakeLane {
            track,
            name: format!("Take {n}"),
        });
        studio.run(Command::SetTakeLaneSourceClip {
            id: lane,
            source_clip: Some(clip),
        });
        picks.push((lane, clip));
    }
    studio.run(Command::SetCompRegion {
        take_lane: picks[0].0,
        active_ranges: vec![
            (Tick(0), Tick(40), picks[0].1),
            (Tick(40), Tick(80), picks[1].1),
            (Tick(80), Tick(120), picks[2].1),
        ],
    });
    (studio, picks[1].1)
}

#[test]
fn live_clip_mute_does_not_release_a_comp_handle_over_the_next_take() {
    let (mut studio, middle) = comp_fixture();
    let mut store = studio.store(BUDGET);
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), live_plan(&studio, &mut store)).unwrap();
    engine.play().unwrap();
    let mut pre = vec![0.0; 2 * 1_620];
    process_partitioned(&mut processor, &mut pre, 83);
    assert_eq!(pre[2 * 1_619], 0.5);
    mute(&mut studio, middle);
    engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
    let mut swap = [0.0; 2 * (380 + 500)];
    process_rt_partitioned(&mut processor, &mut swap, 31);
    assert!((0.48..0.5).contains(&swap[0]));
    assert!(swap[2 * 379].abs() < LIVE_EPS);
    let expected = samples(
        build_faded(&studio.project, &mut studio.store(BUDGET), RATE),
        RATE,
        2_000,
        500,
        113,
    );
    assert_eq!(expected[2 * 499], 0.75);
    assert_eq!(&swap[2 * 380..], expected.as_slice());
}

#[test]
fn live_clip_mute_retargets_a_full_overlap_without_dropping_pending_releases() {
    const N: usize = purloom_engine::MAX_OVERLAP;
    let mut studio = Studio::new();
    let track = studio.track();
    let mut ids = Vec::new();
    let levels: [[f32; 2]; N] =
        std::array::from_fn(|i| [(i + 1) as f32 / 256.0, (N - i) as f32 / 512.0]);
    for (n, [l, r]) in levels.iter().copied().enumerate() {
        let source = studio.float(
            &format!("layer-{n}.wav"),
            &constant_stereo(l, r, 8192),
            2,
            RATE,
        );
        ids.push(studio.clip(track, source, 0, 0, 8192));
    }
    let mut store = studio.store(BUDGET);
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), live_plan(&studio, &mut store)).unwrap();
    engine.play().unwrap();
    let mut before = vec![0.0; 2 * LIVE_PRE];
    process_partitioned(&mut processor, &mut before, 97);
    let mut gains = [purloom_dsp::Ramp::new(1.0); N];
    for (step, frames) in [37, 127, 97, 97, 240, 700, 630].into_iter().enumerate() {
        for (n, (&clip, gain)) in ids.iter().zip(&mut gains).enumerate() {
            let muted = match step {
                0 => n % 2 == 0,
                1 | 5 => true,
                2 | 3 => n % 4 == 0,
                4 => n % 3 == 0,
                _ => false,
            };
            let target = if muted { 0.0 } else { 1.0 };
            if gain.target() != target {
                if muted {
                    mute(&mut studio, clip);
                } else {
                    studio.run(Command::SetClipMixProps { clip, props: None });
                }
                gain.set_target(target, RATE / 100);
            }
        }
        engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
        let mut signal = vec![0.0; frames * 2];
        process_rt_partitioned(&mut processor, &mut signal, 61);
        assert_eq!(engine.collect_retired(), 1);
        for (frame, heard) in signal.chunks_exact(2).enumerate() {
            let mut wanted = [0.0; 2];
            for (gain, [l, r]) in gains.iter_mut().zip(&levels) {
                let level = gain.next_value();
                wanted[0] += level * *l;
                wanted[1] += level * *r;
            }
            for (&sample, expected) in heard.iter().zip(wanted) {
                assert!(
                    (sample - expected).abs() < LIVE_EPS,
                    "step {step} frame {frame}: {sample} vs {expected}"
                );
            }
        }
    }
}

#[test]
fn live_clip_mute_does_not_transfer_audio_between_documents_with_reused_ids() {
    let (first, clip) = comp_fixture();
    let mut store = first.store(BUDGET);
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), live_plan(&first, &mut store)).unwrap();
    engine.play().unwrap();
    let mut pre = vec![0.0; 2 * 1_400];
    process_partitioned(&mut processor, &mut pre, 73);
    assert_eq!(pre[2 * 1_399], 0.5);
    let mut other = Studio::new();
    let track = other.track();
    let mut selected = None;
    for n in 0..2 {
        let asset = other.float(&format!("replacement-{n}.wav"), &[0.0625; 3_000], 1, RATE);
        let sample = other.clip(track, asset, 0, 0, 3_000);
        let lane = LaneId(other.project.next_id());
        other.run(Command::AddTakeLane {
            track,
            name: format!("Other {n}"),
        });
        other.run(Command::SetTakeLaneSourceClip {
            id: lane,
            source_clip: Some(sample),
        });
        mute(&mut other, sample);
        selected = Some(sample);
    }
    assert_eq!(selected, Some(clip));
    engine
        .swap_plan(live_plan(&other, &mut other.store(BUDGET)))
        .unwrap();
    let mut swap = [0.0; 2 * 700];
    process_rt_partitioned(&mut processor, &mut swap, 89);
    assert!(swap.iter().all(|value| *value == 0.0));
}

#[test]
fn a_muted_comp_pick_remains_silent_without_a_crossfade_or_take_fallback() {
    let (mut studio, middle) = comp_fixture();
    mute(&mut studio, middle);
    let compiled = build(&studio.project, &mut studio.store(BUDGET), RATE);
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let heard = channel(&samples(compiled, RATE, 0, 3_000, 173), 0);
    assert!(heard[..1_000].iter().all(|sample| *sample == 0.25));
    assert!(heard[1_000..2_000].iter().all(|sample| *sample == 0.0));
    assert!(heard[2_000..].iter().all(|sample| *sample == 0.75));
}

#[test]
fn a_muted_stretched_clip_does_not_extend_the_audible_end_or_cut_the_effect_tail() {
    let mut studio = Studio::new();
    let track = studio.track();
    let impulse = studio.float("impulse.wav", &[1.0], 1, RATE);
    studio.clip(track, impulse, 0, 0, 1);
    studio.device(
        track,
        "purloom.peq",
        1,
        true,
        &[("gain_db", 0.9), ("q", 0.8)],
    );
    let baseline = build(&studio.project, &mut studio.store(BUDGET), RATE);
    let tail = baseline.tail_frames;
    let slow = studio.float("stretch.wav", &[0.125; 4_800], 1, RATE);
    let clip = studio.clip(track, slow, 240, 0, 4_800);
    studio.run(Command::SetClipStretch {
        id: clip,
        length: Some(Tick(288)),
    });
    mute(&mut studio, clip);
    assert_eq!(studio.project.clip_end(clip), Some(Tick(528)));
    let compiled = build(&studio.project, &mut studio.store(BUDGET), RATE);
    assert_eq!(compiled.content_end, 1);
    assert_eq!(compiled.tail_frames, tail);
    let expected = samples(baseline, RATE, 0, 13_250, 270);
    assert!(expected[2..].iter().any(|sample| sample.abs() > 1e-6));
    assert_eq!(samples(compiled, RATE, 0, 13_250, 270), expected);
    studio.run(Command::SetClipWarpSpec {
        clip,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: vec![
                WarpPin {
                    source_frame: 0,
                    song_tick: Tick(240),
                    locked: true,
                },
                WarpPin {
                    source_frame: 4_800,
                    song_tick: Tick(528),
                    locked: true,
                },
            ],
        }),
    });
    let warped = build(&studio.project, &mut studio.store(BUDGET), RATE);
    assert_eq!(warped.content_end, 1);
    assert_eq!(warped.tail_frames, tail);
    assert_eq!(samples(warped, RATE, 0, 13_250, 270), expected);
}

#[test]
fn a_muted_launcher_slot_is_active_without_falling_back_to_the_arranger() {
    let mut studio = Studio::new();
    let track = studio.track();
    let wave = studio.float("launcher.wav", &[0.5; 1_000], 1, RATE);
    let clip = studio.clip(track, wave, 0, 0, 1_000);
    let slot = LauncherSlot { track, scene: 0 };
    studio.run(Command::CopyToLauncher { clip, slot });
    let launch_clip = studio.project.launcher_slots()[&slot].id();
    mute(&mut studio, launch_clip);
    let live = compile_live(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        RATE,
    )
    .unwrap();
    let report = Arc::clone(live.plan.buses()[0].launcher_report().unwrap());
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), live.plan).unwrap();
    let mut out = [0.0; 2 * 256];
    engine.play().unwrap();
    processor.process(&mut out);
    assert_eq!(out[2 * 192], 0.5);
    engine
        .launcher(LauncherAction::Scene(0), LaunchTiming::Immediate)
        .unwrap();
    processor.process(&mut out);
    assert_eq!(report.state().source, LauncherSource::Clip(0));
    assert!(out.iter().all(|sample| *sample == 0.0));
}

#[test]
fn contiguous_slices_do_not_inherit_an_adjacent_slices_gain_reverse_or_loop() {
    let mut studio = Studio::new();
    let track = studio.track();
    let wave: Vec<f32> = (0..2_000).map(|n| n as f32 / 4_000.0).collect();
    let asset = studio.float("ramp.wav", &wave, 1, RATE);
    studio.clip(track, asset, 0, 0, 1_000);
    let second = studio.clip(track, asset, 40, 1_000, 1_000);
    mix(
        &mut studio,
        second,
        ClipMixProps {
            gain_db: -6.0206,
            reverse: true,
            loop_enabled: true,
            loop_length_ticks: Some(Tick(10)),
            ..Default::default()
        },
    );
    let compiled = build(&studio.project, &mut studio.store(BUDGET), RATE);
    let heard = channel(&samples(compiled, RATE, 0, 2_000, 127), 0);
    assert_eq!(&heard[..1_000], &wave[..1_000]);
    let reversed: Vec<_> = wave[1_000..1_250].iter().rev().map(|x| x * 0.5).collect();
    for (block, samples) in heard[1_000..].chunks_exact(250).enumerate() {
        for (frame, (&got, &expected)) in samples.iter().zip(&reversed).enumerate() {
            assert!(
                (got - expected).abs() < 1e-6,
                "{block}:{frame}: got {got}, wanted {expected}"
            );
        }
    }
}

const LIVE_PRE: usize = 1_379;
const LIVE_HOLD: usize = 733;
const LIVE_SETTLE: usize = 512;
const LIVE_EPS: f32 = 1e-6;

fn live_plan(studio: &Studio, store: &mut AssetStore) -> RenderPlan {
    let compiled = compile_live(&studio.project, store, &ModuleRegistry::builtin(), RATE).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    compiled.plan
}

fn process_partitioned(processor: &mut Processor, out: &mut [f32], block: usize) {
    for chunk in out.chunks_mut(2 * block) {
        processor.process(chunk);
    }
}

fn process_rt_partitioned(processor: &mut Processor, out: &mut [f32], block: usize) {
    // The swap has already been queued by the control thread. Count heap events here,
    // from taking the command in the first callback through the end of the window.
    let events = heap_events_during(|| process_partitioned(processor, out, block));
    assert_eq!(
        events, 0,
        "heap activity while processing the live clip plan"
    );
}

#[test]
fn live_clip_mute_and_restore_ramp_without_changing_a_same_track_overlap() {
    const SOURCE: f32 = 0.5;
    const NEIGHBOR: f32 = 0.125;
    const QUICK: usize = 37;
    const FRAMES: usize = LIVE_PRE + 3 * LIVE_HOLD + QUICK;
    let render = |block| {
        let mut studio = Studio::new();
        let track = studio.track();
        let target = studio.float("target.wav", &constant_stereo(SOURCE, 0.0, 8192), 2, RATE);
        let neighbor = studio.float(
            "neighbor.wav",
            &constant_stereo(NEIGHBOR, NEIGHBOR, 8192),
            2,
            RATE,
        );
        let target = studio.clip(track, target, 0, 0, 8192);
        studio.clip(track, neighbor, 0, 0, 8192);

        let mut store = studio.store(BUDGET);
        let (mut engine, mut processor) =
            Engine::new(EngineConfig::new(RATE), live_plan(&studio, &mut store)).unwrap();
        engine.play().unwrap();
        let mut out = vec![0.0; 2 * FRAMES];
        process_partitioned(&mut processor, &mut out[..2 * LIVE_PRE], block);
        let mut frame = LIVE_PRE;
        for (muted, duration) in [
            (true, LIVE_HOLD),
            (false, LIVE_HOLD),
            (true, QUICK),
            (false, LIVE_HOLD),
        ] {
            if muted {
                mute(&mut studio, target);
            } else {
                studio.run(Command::SetClipMixProps {
                    clip: target,
                    props: None,
                });
            }
            engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
            process_rt_partitioned(
                &mut processor,
                &mut out[2 * frame..2 * (frame + duration)],
                block,
            );
            frame += duration;
        }
        out
    };

    let out = render(17);
    let left = channel(&out, 0);
    let dry = SOURCE + NEIGHBOR;
    assert!((left[LIVE_PRE - 1] - dry).abs() < LIVE_EPS);
    // The right channel is only the same-track neighbor, including across each swap.
    assert!(channel(&out, 1)[LIVE_PRE - 1..]
        .iter()
        .all(|sample| (sample - NEIGHBOR).abs() < LIVE_EPS));
    assert!(left[LIVE_PRE - 1..]
        .iter()
        .all(|&sample| (NEIGHBOR - LIVE_EPS..=dry + LIVE_EPS).contains(&sample)));
    for (frame, pair) in left[LIVE_PRE - 1..].windows(2).enumerate() {
        assert!(
            (pair[1] - pair[0]).abs() < SOURCE / 8.0,
            "clip switched abruptly at frame {}: {pair:?}",
            LIVE_PRE + frame
        );
    }

    let check = |start: usize, settled: f32| {
        // At 48 kHz this allows approximately the live mix's 10 ms window, not a specific curve.
        let phase = &left[start..start + LIVE_HOLD];
        assert!(phase[..LIVE_SETTLE]
            .iter()
            .any(|&sample| (NEIGHBOR + 0.025..dry - 0.025).contains(&sample)));
        assert!(phase[LIVE_SETTLE..]
            .iter()
            .all(|sample| (sample - settled).abs() < LIVE_EPS));
    };
    check(LIVE_PRE, NEIGHBOR);
    check(LIVE_PRE + LIVE_HOLD, dry);
    let quickly_reversed = LIVE_PRE + 2 * LIVE_HOLD + QUICK;
    assert!(left[quickly_reversed - 1] < dry - LIVE_EPS);
    assert!(left[quickly_reversed + LIVE_SETTLE..]
        .iter()
        .all(|sample| (sample - dry).abs() < LIVE_EPS));

    for (i, (a, b)) in out.iter().zip(render(257)).enumerate() {
        assert!(
            (a - b).abs() < LIVE_EPS,
            "callback partition changed sample {i}: {a} vs {b}"
        );
    }
}

#[test]
fn live_clip_mute_preserves_already_fed_effect_tail() {
    const AFTER: usize = 4_096;
    let render = |swap| {
        let mut studio = Studio::new();
        let track = studio.track();
        let mut signal = [0.0; 8192];
        signal[LIVE_PRE - 17] = 0.5;
        let asset = studio.float("impulse.wav", &signal, 1, RATE);
        let clip = studio.clip(track, asset, 0, 0, signal.len() as i64);
        // Free-running wet delay (~31 ms); the impulse exits after even the generous settle window.
        studio.device(
            track,
            "purloom.delay",
            1,
            true,
            &[("sync", 0.0), ("time_ms", 0.45), ("mix", 1.0)],
        );

        let mut store = studio.store(BUDGET);
        let (mut engine, mut processor) =
            Engine::new(EngineConfig::new(RATE), live_plan(&studio, &mut store)).unwrap();
        engine.play().unwrap();
        let mut warm = vec![0.0; 2 * LIVE_PRE];
        process_partitioned(&mut processor, &mut warm, 113);
        if swap {
            mute(&mut studio, clip);
            engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
        }
        let mut wet = vec![0.0; 2 * AFTER];
        process_rt_partitioned(&mut processor, &mut wet, 113);
        if swap {
            assert_eq!(
                engine.collect_retired(),
                1,
                "tail probe did not consume the swap"
            );
        }
        wet
    };

    let expected = render(false);
    assert!(
        expected[2 * LIVE_SETTLE..]
            .iter()
            .any(|sample| sample.abs() > 1e-4),
        "fixture must produce an audible delayed tail"
    );
    let actual = render(true);
    for (i, (a, b)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - b).abs() < LIVE_EPS,
            "mute changed effect tail at sample {i}: {a} vs {b}"
        );
    }
}

#[test]
fn live_clip_mute_in_a_merged_run_preserves_the_next_piece() {
    const PIECE: usize = 2_800;
    const PIECE_TICKS: i64 = 112; // 48 kHz, 120 BPM.
    const CUT: usize = 1_200;
    let levels = [0.25, 0.5, 0.75, 0.375];
    let check_ramp = |before: f32, after: f32, interleaved: &[f32], part| {
        let mut previous = before;
        let step = (before - after).abs() / 8.0;
        let heard = channel(interleaved, 0);
        for &sample in &heard {
            assert!(
                (sample - previous).abs() < step,
                "piece {part} jumped from {previous} to {sample}"
            );
            previous = sample;
        }
        assert!(heard[..LIVE_SETTLE]
            .iter()
            .any(|sample| (sample - before).abs() > 0.01 && (sample - after).abs() > 0.01));
        assert!(heard[LIVE_SETTLE..]
            .iter()
            .all(|sample| (sample - after).abs() < LIVE_EPS));
    };

    for part in [1, 2] {
        let mut studio = Studio::new();
        studio.run(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            mode: EdgeFadeMode::OnDemand,
        }));
        let track = studio.track();
        let wave = levels.map(|level| [level; PIECE]).concat();
        let asset = studio.float("one-asset.wav", &wave, 1, RATE);
        let clips: [ClipId; 4] = std::array::from_fn(|i| {
            studio.clip(
                track,
                asset,
                i as i64 * PIECE_TICKS,
                (i * PIECE) as i64,
                PIECE as i64,
            )
        });
        let mut store = studio.store(BUDGET);
        for restore in [false, true] {
            let plan = live_plan(&studio, &mut store);
            assert_eq!(
                plan.buses()[0].clips.len(),
                1,
                "fixture must use the merged source run"
            );
            assert_eq!(plan.buses()[0].clips[0].frames, wave.len() as u64);
            let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
            let swap_at = part * PIECE + CUT;
            engine.seek((swap_at - LIVE_HOLD) as i64).unwrap();
            engine.play().unwrap();
            let mut warm = [0.0; 2 * LIVE_HOLD];
            process_partitioned(&mut processor, &mut warm, 131);
            assert_eq!(processor.position(), swap_at as i64);
            let level = levels[part];
            assert!((warm[2 * LIVE_HOLD - 2] - level).abs() < LIVE_EPS);

            mute(&mut studio, clips[part]);
            engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
            let mut falling = [0.0; 2 * LIVE_HOLD];
            process_rt_partitioned(&mut processor, &mut falling, 131);
            check_ramp(level, 0.0, &falling, part);

            if restore {
                studio.run(Command::SetClipMixProps {
                    clip: clips[part],
                    props: None,
                });
                engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
            }
            let remaining = PIECE - CUT - LIVE_HOLD;
            let mut next = vec![0.0; 2 * (remaining + 127)];
            process_rt_partitioned(&mut processor, &mut next, 131);
            if restore {
                check_ramp(0.0, level, &next[..2 * remaining], part);
            } else {
                assert!(next[..2 * remaining]
                    .iter()
                    .all(|sample| sample.abs() < LIVE_EPS));
                studio.run(Command::SetClipMixProps {
                    clip: clips[part],
                    props: None,
                });
            }
            assert!(
                next[2 * remaining..]
                    .iter()
                    .all(|sample| (sample - levels[part + 1]).abs() < LIVE_EPS),
                "piece {} after muted/edited piece {part} changed at its first sample",
                part + 1
            );
        }
    }
}

#[test]
fn live_clip_mute_does_not_desync_an_unedited_repitch_on_the_same_track() {
    enum Change {
        None,
        Recompile,
        Mute,
    }
    const SOURCE_FRAMES: usize = 9_600;
    let render = |change| {
        let mut studio = Studio::new();
        let track = studio.track();
        let dry = studio.float(
            "dry.wav",
            &constant_stereo(0.25, 0.0, SOURCE_FRAMES),
            2,
            RATE,
        );
        let dry = studio.clip(track, dry, 0, 0, SOURCE_FRAMES as i64);
        // The right channel uniquely identifies source position, including after non-uniform repitch.
        let wave: Vec<_> = (0..SOURCE_FRAMES)
            .flat_map(|i| [0.0, 0.03125 + i as f32 / 16_384.0])
            .collect();
        let asset = studio.float("right-position.wav", &wave, 2, RATE);
        let warped = studio.clip(track, asset, 0, 0, SOURCE_FRAMES as i64);
        studio.run(Command::SetClipWarpSpec {
            clip: warped,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: [(0, 0), (7_200, 192), (9_600, 384)]
                    .into_iter()
                    .map(|(source_frame, tick)| WarpPin {
                        source_frame,
                        song_tick: Tick(tick),
                        locked: true,
                    })
                    .collect(),
            }),
        });

        let mut store = studio.store(BUDGET);
        let (mut engine, mut processor) =
            Engine::new(EngineConfig::new(RATE), live_plan(&studio, &mut store)).unwrap();
        engine.play().unwrap();
        let mut warm = [0.0; 2 * LIVE_PRE];
        process_partitioned(&mut processor, &mut warm, 131);
        match change {
            Change::None => {}
            Change::Recompile | Change::Mute => {
                if matches!(change, Change::Mute) {
                    mute(&mut studio, dry);
                }
                engine.swap_plan(live_plan(&studio, &mut store)).unwrap();
            }
        }
        let mut heard = [0.0; 2 * LIVE_HOLD];
        process_rt_partitioned(&mut processor, &mut heard, 131);
        heard
    };

    let uninterrupted = render(Change::None);
    let recompiled = render(Change::Recompile);
    let muted = render(Change::Mute);
    // First warp interval reads source frames 1.5x faster than the song playhead.
    let wanted = 0.03125 + (LIVE_PRE as f32 * 1.5) / 16_384.0;
    assert!(
        (uninterrupted[1] - wanted).abs() < 1e-5,
        "fixture did not render nontrivial warp"
    );
    assert!((recompiled[2 * LIVE_SETTLE] - 0.25).abs() < LIVE_EPS);
    assert!(
        muted[2 * LIVE_SETTLE].abs() < LIVE_EPS,
        "plain left clip never muted"
    );
    for i in 0..LIVE_HOLD {
        let sample = 2 * i + 1;
        assert!(
            (recompiled[sample] - uninterrupted[sample]).abs() < LIVE_EPS,
            "even the unchanged recompile reset the right warp at frame {i}"
        );
        assert!(
            (muted[sample] - recompiled[sample]).abs() < LIVE_EPS,
            "muting only the left clip disturbed the right warp at frame {i}"
        );
    }
}
