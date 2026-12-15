mod alloc_common;
mod compile_common;

use std::sync::Arc;

use alloc_common::heap_events_during;
use compile_common::{Studio, BUDGET};
use purloom_audio_io::AssetStore;
use purloom_core::{
    ClipId, ClipMixProps, ClipWarpSpec, Command, EdgeFades, LaneId, LauncherSlot, Tick,
    WarpStretchMode,
};
use purloom_dsp::Ramp;
use purloom_engine::{
    compile_live, Engine, EngineConfig, LaunchTiming, LauncherAction, ModuleRegistry, Processor,
    RenderPlan,
};

const RATE: u32 = 48_000;
const FADE: usize = RATE as usize / 100;
const SOURCE_FRAMES: usize = 8192;
const LEVEL: f32 = 0.25;

#[derive(Clone, Copy, Debug)]
enum Source {
    Arranger,
    Warp,
    Launcher,
}

fn session() -> Studio {
    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    studio
}

fn plan(studio: &Studio, store: &mut AssetStore) -> RenderPlan {
    let compiled = compile_live(&studio.project, store, &ModuleRegistry::builtin(), RATE).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    compiled.plan
}

fn set_muted(studio: &mut Studio, clip: ClipId) {
    studio.run(Command::SetClipMixProps {
        clip,
        props: Some(ClipMixProps {
            muted: true,
            ..Default::default()
        }),
    });
}

fn process(processor: &mut Processor, out: &mut [f32], chunk: usize) {
    let events = heap_events_during(|| {
        for part in out.chunks_mut(2 * chunk) {
            processor.process(part);
        }
    });
    assert_eq!(events, 0, "allocation or free in the audio callback");
}

fn verify_retirement(source: Source, chunk: usize) {
    let mut studio = session();
    let track = studio.track();
    let asset = studio.float("owned.wav", &[LEVEL; SOURCE_FRAMES], 1, RATE);
    let original = studio.clip(track, asset, 0, 0, SOURCE_FRAMES as i64);
    let clip = match source {
        Source::Arranger => original,
        Source::Warp => {
            studio.run(Command::SetClipWarpSpec {
                clip: original,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::RePitch,
                    pins: Vec::new(),
                }),
            });
            original
        }
        Source::Launcher => {
            let slot = LauncherSlot { track, scene: 0 };
            studio.run(Command::CopyToLauncher {
                clip: original,
                slot,
            });
            let launcher = studio.project.launcher_slots()[&slot].id();
            studio.run(Command::RemoveClip { id: original });
            assert_eq!(studio.project.launcher_slots()[&slot].id(), launcher);
            launcher
        }
    };

    let mut store = studio.store(BUDGET);
    let (mut engine, mut processor) =
        Engine::new(EngineConfig::new(RATE), plan(&studio, &mut store)).unwrap();
    let pcm = Arc::downgrade(&store.get(&studio.project.assets()[&asset], RATE).unwrap());
    let resident = store.resident_bytes();
    assert!(resident > 0);

    engine.play().unwrap();
    if matches!(source, Source::Launcher) {
        engine
            .launcher(LauncherAction::Scene(0), LaunchTiming::Immediate)
            .unwrap();
    }
    let mut warm = [0.0; 2 * 1024];
    process(&mut processor, &mut warm, chunk);
    assert!((warm[2046] - LEVEL).abs() < 1e-5, "{source:?}");
    let position = processor.position();

    set_muted(&mut studio, clip);
    let muted = plan(&studio, &mut store);
    assert!(muted.buses()[0].clips.is_empty());
    engine.swap_plan(muted).unwrap();
    let mut tail = [0.0; 2 * (FADE + 769)];
    process(&mut processor, &mut tail, chunk);
    assert!(tail[0] > 0.2, "{source:?} did not fade out");
    assert!(tail[2 * FADE..].iter().all(|&sample| sample == 0.0));
    assert!(processor.is_playing());
    assert_eq!(processor.position(), position + (tail.len() / 2) as i64);

    engine.collect_retired();
    assert_eq!(
        store.evict_unused(),
        resident,
        "{source:?} PCM is still pinned after the audible release ended"
    );
    assert_eq!(pcm.strong_count(), 0);
}

#[test]
fn muted_live_arranger_pcm_can_be_evicted_without_another_plan_swap() {
    verify_retirement(Source::Arranger, 17);
}

#[test]
fn muted_live_warp_retires_its_pcm_and_voice_without_another_plan_swap() {
    verify_retirement(Source::Warp, 257);
}

#[test]
fn muted_live_launcher_pcm_can_be_evicted_without_another_plan_swap() {
    verify_retirement(Source::Launcher, 17);
}

fn comp_region(muted: bool) -> (Studio, ClipId) {
    let mut studio = session();
    let track = studio.track();
    let a = studio.float("first.wav", &[0.25; 3_000], 1, RATE);
    let b = studio.float("second.wav", &[0.75; 3_000], 1, RATE);
    let first = studio.clip(track, a, 0, 0, 3_000);
    let second = studio.clip(track, b, 0, 0, 3_000);
    let lane = LaneId(studio.project.next_id());
    studio.run(Command::AddTakeLane {
        track,
        name: "Pick".into(),
    });
    studio.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![(Tick(0), Tick(40), first), (Tick(40), Tick(80), second)],
    });
    let mut flags = studio.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = true;
    flags.comp_settings.crossfade_ms = 10.0;
    flags.comp_settings.curve = 0.0;
    studio.run(Command::SetProjectStudioFlags { flags });
    if muted {
        set_muted(&mut studio, second);
    }
    (studio, second)
}

#[test]
fn a_mid_seam_switch_blends_the_neighbor_envelope_up_to_the_raw_comp_cut() {
    for was_muted in [false, true] {
        let (mut studio, second) = comp_region(was_muted);
        let mut store = studio.store(BUDGET);
        let (mut engine, mut processor) =
            Engine::new(EngineConfig::new(RATE), plan(&studio, &mut store)).unwrap();
        engine.play().unwrap();
        let mut pre = [0.0; 2 * 900];
        process(&mut processor, &mut pre, 113);
        studio.run(Command::SetClipMixProps {
            clip: second,
            props: (!was_muted).then_some(ClipMixProps {
                muted: true,
                ..Default::default()
            }),
        });
        engine.swap_plan(plan(&studio, &mut store)).unwrap();
        let mut tail = [0.0; 2 * 137];
        process(&mut processor, &mut tail, 17);
        let mut gain = Ramp::new(if was_muted { 0.0 } else { 1.0 });
        gain.set_target(if was_muted { 1.0 } else { 0.0 }, 100);
        for (i, pair) in tail.chunks_exact(2).enumerate() {
            let blend = gain.next_value();
            let audible = 0.25 * (339 - i) as f32 / 480.0 + 0.75 * (140 + i) as f32 / 480.0;
            let new_take_only = if i < 100 { 0.25 } else { 0.0 };
            let expected = audible * blend + new_take_only * (1.0 - blend);
            assert!(
                pair.iter().all(|&sample| (sample - expected).abs() < 2e-6),
                "was_muted={was_muted} frame={i} {pair:?} != {expected}"
            );
        }
    }
}

#[test]
fn muting_a_source_selected_by_two_overlapping_take_lanes_releases_both_slices() {
    let mut studio = session();
    let track = studio.track();
    let asset = studio.float("take.wav", &[LEVEL; SOURCE_FRAMES], 1, RATE);
    let clip = studio.clip(track, asset, 0, 0, SOURCE_FRAMES as i64);
    let mut flags = studio.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = false;
    studio.run(Command::SetProjectStudioFlags { flags });
    for name in ["First comp", "Second comp"] {
        let lane = LaneId(studio.project.next_id());
        studio.run(Command::AddTakeLane {
            track,
            name: name.into(),
        });
        studio.run(Command::SetCompRegion {
            take_lane: lane,
            active_ranges: vec![(Tick(0), Tick(80), clip)],
        });
    }

    let mut store = studio.store(BUDGET);
    let initial = plan(&studio, &mut store);
    assert_eq!(initial.buses()[0].clips.len(), 2);
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), initial).unwrap();
    engine.play().unwrap();
    let mut warm = [0.0; 2 * 1000];
    process(&mut processor, &mut warm, 257);
    assert_eq!(warm[1998], 2.0 * LEVEL);

    set_muted(&mut studio, clip);
    engine.swap_plan(plan(&studio, &mut store)).unwrap();
    let mut tail = [0.0; 2 * (FADE + 41)];
    process(&mut processor, &mut tail, 17);
    let mut gain = Ramp::new(1.0);
    gain.set_target(0.0, FADE as u32);
    for (frame, pair) in tail.chunks_exact(2).enumerate() {
        let wanted = 2.0 * LEVEL * gain.next_value();
        assert!(
            pair.iter().all(|&sample| (sample - wanted).abs() < 1e-6),
            "frame {frame}: {pair:?} != {wanted}"
        );
    }
}
