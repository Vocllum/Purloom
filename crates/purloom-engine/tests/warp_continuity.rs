mod alloc_common;
mod compile_common;

use std::f64::consts::TAU;
use std::sync::Arc;

use compile_common::{build_faded, Studio, BUDGET};
use purloom_audio_io::AssetStore;
use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, Tick, TrackId, WarpPin, WarpStretchMode, PPQ,
};
use purloom_engine::{
    compile_track, Budget, Engine, EngineConfig, ModuleRegistry, Processor, RenderPlan,
};

const RATE: u32 = 48_000;
const SOURCE_FRAMES: usize = RATE as usize;
const BLOCK: usize = 257;
const WARM_BLOCKS: usize = 117;
const SWAP_FRAME: i64 = (BLOCK * WARM_BLOCKS) as i64;

type AudioBlock = [f32; 2 * BLOCK];

fn tone() -> Vec<f32> {
    (0..SOURCE_FRAMES)
        .map(|frame| {
            let t = frame as f64 / f64::from(RATE);
            (0.15 * (451.0 * TAU * t).sin() + 0.08 * (823.0 * TAU * t).sin()) as f32
        })
        .collect()
}

fn pins(studio: &mut Studio, clip: ClipId, midpoint: u64) {
    studio.run(Command::SetClipWarpSpec {
        clip,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: [(0, 0), (midpoint, PPQ), (SOURCE_FRAMES as u64, 3 * PPQ)]
                .into_iter()
                .map(|(source_frame, tick)| WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .collect(),
        }),
    });
}

fn fixture(signal: &[f32]) -> (Studio, TrackId, ClipId) {
    let mut studio = Studio::new();
    let track = studio.track();
    studio.mix(track, 1.0, -1.0, false, false);
    let source = studio.float("warped.wav", signal, 1, RATE);
    let clip = studio.clip(track, source, 0, 0, SOURCE_FRAMES as i64);
    studio.run(Command::SetClipMixProps {
        clip,
        props: Some(ClipMixProps {
            pitch_semitones: 7.0,
            ..ClipMixProps::default()
        }),
    });
    pins(&mut studio, clip, 8_000);
    (studio, track, clip)
}

fn plan(studio: &Studio, store: &mut AssetStore) -> RenderPlan {
    let built = build_faded(&studio.project, store, RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    assert_eq!(built.content_end, 72_000);
    assert_eq!(built.plan.buses()[0].clips[0].pitch_semitones, 7.0);
    built.plan
}

fn started(plan: RenderPlan, start: i64) -> (Engine, Processor) {
    let (mut control, processor) = Engine::new(EngineConfig::new(RATE), plan).unwrap();
    if start != 0 {
        control.seek(start).unwrap();
    }
    control.play().unwrap();
    (control, processor)
}

fn block(processor: &mut Processor) -> AudioBlock {
    let mut out = [0.0; 2 * BLOCK];
    processor.process(&mut out);
    assert!(out.iter().all(|sample| sample.is_finite()));
    out
}

fn warm(processor: &mut Processor) -> AudioBlock {
    let mut last = [0.0; 2 * BLOCK];
    for _ in 0..WARM_BLOCKS {
        last = block(processor);
    }
    assert_eq!(processor.position(), SWAP_FRAME);
    assert!(last.iter().step_by(2).any(|sample| sample.abs() > 0.1));
    last
}

fn left_error(actual: &AudioBlock, expected: &AudioBlock) -> f32 {
    actual
        .iter()
        .zip(expected)
        .step_by(2)
        .map(|(&actual, &expected)| (actual - expected).abs())
        .fold(0.0, f32::max)
}

#[test]
fn warp_mute_uses_the_actual_voice_during_release_and_mid_ramp_reversal() {
    let (mut studio, _, clip) = fixture(&tone());
    let mut store = studio.store(BUDGET);
    let (mut engine, mut actual) = started(plan(&studio, &mut store), 0);
    let (_reference_engine, mut reference) = started(plan(&studio, &mut store), 0);
    assert_eq!(warm(&mut actual), warm(&mut reference));
    let mut gain = purloom_dsp::Ramp::new(1.0);
    for (muted, n, flip) in [
        (true, 37, true),
        (true, 29, false),
        (false, 512, true),
        (true, 593, true),
    ] {
        if flip {
            studio.run(Command::SetClipMixProps {
                clip,
                props: Some(ClipMixProps {
                    pitch_semitones: 7.0,
                    muted,
                    ..ClipMixProps::default()
                }),
            });
            gain.set_target(if muted { 0.0 } else { 1.0 }, RATE / 100);
        }
        let incoming = build_faded(&studio.project, &mut store, RATE);
        assert!(
            incoming.diagnostics.is_empty(),
            "{:?}",
            incoming.diagnostics
        );
        assert_eq!(incoming.plan.buses()[0].clips.is_empty(), muted);
        engine.swap_plan(incoming.plan).unwrap();
        let mut expected = vec![0.0; 2 * n];
        let mut got = vec![0.0; 2 * n];
        for chunk in expected.chunks_mut(2 * 47) {
            reference.process(chunk);
        }
        let heap = alloc_common::heap_events_during(|| {
            for chunk in got.chunks_mut(2 * 47) {
                actual.process(chunk);
            }
        });
        assert_eq!(heap, 0);
        assert_eq!(engine.collect_retired(), 1);
        for (frame, (&heard, &dry)) in got.iter().zip(&expected).step_by(2).enumerate() {
            let target = dry * gain.next_value();
            assert!(
                (heard - target).abs() < 2e-6,
                "muted={muted}, n={n}, frame={frame}, heard={heard}, want={target}"
            );
        }
    }
}

#[test]
fn a_seek_during_warp_release_cannot_reveal_the_previous_audio() {
    let (mut studio, _, clip) = fixture(&tone());
    let mut store = studio.store(BUDGET);
    let (mut engine, mut actual) = started(plan(&studio, &mut store), 0);
    warm(&mut actual);
    studio.run(Command::SetClipMixProps {
        clip,
        props: Some(ClipMixProps {
            pitch_semitones: 7.0,
            muted: true,
            ..ClipMixProps::default()
        }),
    });
    engine
        .swap_plan(build_faded(&studio.project, &mut store, RATE).plan)
        .unwrap();
    let mut release = [0.0; 96];
    actual.process(&mut release);
    assert!(release.iter().any(|x| x.abs() > 0.01));
    engine.seek(SWAP_FRAME + 48).unwrap();
    assert!(block(&mut actual).iter().all(|x| *x == 0.0));
}

#[test]
fn pitched_warp_keeps_phase_when_recompiled_through_full_plan_or_one_bus() {
    let (studio, track, _) = fixture(&tone());
    let mut store = studio.store(BUDGET);
    for whole_plan in [true, false] {
        let initial = plan(&studio, &mut store);
        let reference = plan(&studio, &mut store);
        assert!(Arc::ptr_eq(
            &initial.buses()[0].clips[0].pcm,
            &reference.buses()[0].clips[0].pcm
        ));
        let (mut engine, mut actual) = started(initial, 0);
        let (_unedited, mut reference) = started(reference, 0);
        assert_eq!(warm(&mut actual), warm(&mut reference));
        if whole_plan {
            engine.swap_plan(plan(&studio, &mut store)).unwrap();
        } else {
            let rebuild = compile_track(
                &studio.project,
                &store,
                &ModuleRegistry::builtin(),
                RATE,
                track,
                &mut Budget::new(),
            )
            .unwrap();
            engine.swap_bus(RATE, rebuild.bus).unwrap();
        }
        let error = left_error(&block(&mut actual), &block(&mut reference));
        assert!(
            error <= 2e-6,
            "whole_plan={whole_plan}: audible phase error {error}"
        );
        assert_eq!(engine.collect_retired(), 1);
    }
}

#[test]
fn muting_an_ordinary_neighbor_preserves_the_other_tracks_pitched_warp_phase() {
    let (mut studio, _, _) = fixture(&tone());
    let neighbor = studio.track();
    studio.mix(neighbor, 1.0, 1.0, false, false);
    let dc = studio.float("neighbor.wav", &vec![0.125; SOURCE_FRAMES], 1, RATE);
    studio.clip(neighbor, dc, 0, 0, SOURCE_FRAMES as i64);
    let mut store = studio.store(BUDGET);
    let (mut engine, mut actual) = started(plan(&studio, &mut store), 0);
    let (_unedited, mut reference) = started(plan(&studio, &mut store), 0);
    let heard = warm(&mut actual);
    assert_eq!(heard, warm(&mut reference));
    assert!(heard
        .iter()
        .skip(1)
        .step_by(2)
        .all(|&sample| sample == 0.125));

    studio.mix(neighbor, 1.0, 1.0, true, false);
    engine.swap_plan(plan(&studio, &mut store)).unwrap();
    let mut after = [0.0; 2 * BLOCK];
    for _ in 0..3 {
        after = block(&mut actual);
        let error = left_error(&after, &block(&mut reference));
        assert!(
            error <= 2e-6,
            "muting the right track changed left phase by {error}"
        );
    }
    assert!(after.iter().skip(1).step_by(2).all(|&sample| sample == 0.0));
    assert_eq!(engine.collect_retired(), 1);
}

#[test]
fn changing_an_internal_warp_anchor_uses_the_new_mapping_at_the_swap_position() {
    let (mut studio, _, clip) = fixture(&tone());
    let mut store = studio.store(BUDGET);
    let (mut engine, mut actual) = started(plan(&studio, &mut store), 0);
    let (_unedited, mut reference) = started(plan(&studio, &mut store), 0);
    assert_eq!(warm(&mut actual), warm(&mut reference));
    let old_audio = block(&mut reference);

    pins(&mut studio, clip, 13_000);
    let (_cold, mut expected) = started(plan(&studio, &mut store), SWAP_FRAME);
    let expected = block(&mut expected);
    assert!(left_error(&old_audio, &expected) > 0.05);
    engine.swap_plan(plan(&studio, &mut store)).unwrap();
    let error = left_error(&block(&mut actual), &expected);
    assert!(error <= 2e-6, "retained the old anchor mapping: {error}");
    assert_eq!(engine.collect_retired(), 1);
}

#[test]
fn a_replaced_source_is_not_reused_under_the_same_clip_id_and_warp_parameters() {
    let (studio, track, clip) = fixture(&tone());
    let (replacement, same_track, same_clip) = fixture(&vec![0.375; SOURCE_FRAMES]);
    assert_eq!((track, clip), (same_track, same_clip));
    assert_eq!(
        studio.project.clip_warp_spec(clip),
        replacement.project.clip_warp_spec(same_clip)
    );
    let old = plan(&studio, &mut studio.store(BUDGET));
    let incoming = plan(&replacement, &mut replacement.store(BUDGET));
    assert!(!Arc::ptr_eq(
        &old.buses()[0].clips[0].pcm,
        &incoming.buses()[0].clips[0].pcm
    ));
    let (mut engine, mut actual) = started(old, 0);
    warm(&mut actual);

    engine.swap_plan(incoming).unwrap();
    let heard = block(&mut actual);
    assert!(
        heard
            .chunks_exact(2)
            .all(|frame| (frame[0] - 0.375).abs() <= 1e-6 && frame[1] == 0.0),
        "a new source must be heard from the first sample at the swap"
    );
    assert_eq!(engine.collect_retired(), 1);
}

#[test]
fn beats_arranger_never_touches_the_heap_on_first_play_refill_or_rewind() {
    let mut studio = Studio::new();
    let track = studio.track();
    let frames = 4 * RATE as usize;
    let samples: Vec<_> = (0..frames)
        .map(|i| if i % 3_071 < 32 { 0.75 } else { 0.125 })
        .collect();
    let asset = studio.float("beats.wav", &samples, 1, RATE);
    let clip = studio.clip(track, asset, 0, 0, frames as i64);
    studio.run(Command::SetClipWarpSpec {
        clip,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::Beats,
            pins: [(0, 0), (38_400, 2 * PPQ), (frames as u64, 8 * PPQ)]
                .map(|(source_frame, tick)| WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .to_vec(),
        }),
    });
    let mut store = studio.store(BUDGET);
    let built = build_faded(&studio.project, &mut store, RATE);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    let (mut engine, mut processor) = started(built.plan, 0);
    let mut out = [f32::NAN; 2 * BLOCK];
    for (start, blocks) in [(0, 1), (177_000, 2), (0, 700)] {
        if start != processor.position() {
            engine.seek(start).unwrap();
        }
        let mut audible = false;
        for i in 0..blocks {
            let heap = alloc_common::heap_events_during(|| processor.process(&mut out));
            assert_eq!(heap, 0, "Beats at {start}, block {i}");
            assert!(out.iter().all(|s| s.is_finite()));
            audible |= out.iter().any(|s| s.abs() > 0.01);
        }
        assert!(audible);
    }
}

#[test]
fn switching_into_beats_uses_bounded_scratch_even_after_a_short_final_chunk() {
    use purloom_audio_io::{Pcm, WarpAlgorithm, WarpConfig, WarpMap, WarpStreamer};
    let samples = vec![0.25; 151_101];
    let map = WarpMap::new(RATE, samples.len() as u64, 120.0).unwrap();
    let pcm = Pcm::new(1, samples.into_boxed_slice()).unwrap();
    let mut stream = WarpStreamer::new(pcm, map, WarpAlgorithm::RePitch, WarpConfig::default());
    let bytes = stream.scratch_memory_bytes();
    assert!(bytes < 512 * 1024);
    let mut l = [0.0; BLOCK];
    let mut r = [0.0; BLOCK];
    for at in [150_000, 0, 72_000, 0] {
        let events = alloc_common::heap_events_during(|| {
            stream.set_algorithm(WarpAlgorithm::Polyphonic);
            stream.seek(at);
            stream.set_algorithm(WarpAlgorithm::Beats);
            assert_eq!(stream.read_block(&mut l, &mut r), BLOCK);
        });
        assert_eq!(events, 0, "Beats at {at}");
        assert_eq!(stream.scratch_memory_bytes(), bytes);
        assert!(l.iter().all(|&v| v == 0.25));
        assert_eq!(l, r);
    }
}
