mod compile_common;

use std::sync::Arc;

use compile_common::{build, build_faded, channel, samples, Studio, BUDGET};
use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, EdgeFadeMode, EdgeFades, LaneId, LauncherSlot,
    Tick, WarpPin, WarpStretchMode,
};
use purloom_engine::{
    compile_live, DiagnosticKind, Engine, EngineConfig, LaunchTiming, LauncherAction,
    LauncherSource, ModuleRegistry,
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

#[test]
fn a_muted_comp_pick_remains_silent_without_a_crossfade_or_take_fallback() {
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
    mute(&mut studio, picks[1].1);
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
