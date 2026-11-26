mod compile_common;
mod export_common;

use compile_common::{build_faded, Studio, BUDGET};
use export_common::{decode, export_faded_ok, float_settings, RATE};
use purloom_core::{Command, EdgeFadeMode, EdgeFades, LauncherSlot, Tick};
use purloom_engine::{
    compile_live, compile_track, compile_with_edge_fade, compile_with_event_limit, Budget, Engine,
    EngineConfig, LaunchTiming, LauncherAction, ModuleRegistry, PlanClip,
};

const ON_DEMAND: EdgeFades = EdgeFades {
    length_us: 2_000,
    mode: EdgeFadeMode::OnDemand,
};

fn fades_of(clip: &PlanClip) -> (u32, u32) {
    (clip.fade_in, clip.fade_out)
}

#[test]
fn on_demand_checks_the_peak_at_each_trimmed_edge_in_mono_and_stereo() {
    let threshold = 1.0_f32 / 4_096.0;
    let above = f32::from_bits(threshold.to_bits() + 1);
    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(ON_DEMAND));
    let mut expected = Vec::new();
    for channels in [1_u16, 2] {
        let width = usize::from(channels);
        for (head, tail, frames, fades) in [
            (0.0, 0.0, 200, (0, 0)),
            (threshold, -threshold, 200, (0, 0)),
            (above, threshold, 200, (96, 0)),
            (threshold, above, 200, (0, 96)),
            (-above, 0.0, 200, (96, 0)),
            (0.0, -above, 200, (0, 96)),
            (above, -above, 3, (1, 1)),
        ] {
            let mut samples = vec![0.5; (frames + 2) * width];
            samples[width..2 * width].fill(0.0);
            samples[frames * width..(frames + 1) * width].fill(0.0);
            samples[2 * width - 1] = head;
            samples[frames * width] = tail;
            let asset = studio.float(
                &format!("edge-{}.wav", expected.len()),
                &samples,
                channels,
                RATE,
            );
            let track = studio.track();
            studio.clip(track, asset, 0, 1, frames as i64);
            expected.push(fades);
        }
    }
    let compiled = build_faded(&studio.project, &mut studio.store(BUDGET), RATE);
    assert!(compiled.diagnostics.is_empty());
    let actual: Vec<_> = compiled
        .plan
        .buses()
        .iter()
        .map(|bus| fades_of(&bus.clips[0]))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn live_track_and_event_limited_compiles_use_the_project_and_the_millisecond_override_is_always_on()
{
    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(ON_DEMAND));
    let mut samples = vec![0.5; 1_000];
    samples[0] = 0.0;
    let asset = studio.float("attack.wav", &samples, 1, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 1_000);
    let mut store = studio.store(BUDGET);
    let registry = ModuleRegistry::builtin();
    let live = compile_live(&studio.project, &mut store, &registry, RATE).unwrap();
    let limited = compile_with_event_limit(&studio.project, &store, &registry, RATE, 0).unwrap();
    let single = compile_track(
        &studio.project,
        &store,
        &registry,
        RATE,
        track,
        &mut Budget::new(),
    )
    .unwrap();
    assert_eq!(fades_of(&live.plan.buses()[0].clips[0]), (0, 96));
    assert_eq!(fades_of(&limited.plan.buses()[0].clips[0]), (0, 96));
    assert_eq!(fades_of(&single.bus.clips[0]), (0, 96));
    let overridden = compile_with_edge_fade(&studio.project, &store, &registry, RATE, 3.0).unwrap();
    assert_eq!(fades_of(&overridden.plan.buses()[0].clips[0]), (144, 144));
}

#[test]
fn launcher_audio_keeps_the_project_mode_and_caps_fade_length_at_four_milliseconds() {
    let mut studio = Studio::new();
    studio.run(Command::SetEdgeFades(EdgeFades {
        length_us: 10_000,
        ..ON_DEMAND
    }));
    let mut samples = vec![0.5; 1_000];
    samples[0] = 0.0;
    let asset = studio.float("loop.wav", &samples, 1, RATE);
    let track = studio.track();
    let clip = studio.clip(track, asset, 0, 0, 1_000);
    let slot = LauncherSlot { track, scene: 0 };
    studio.run(Command::CopyToLauncher { clip, slot });
    let registry = ModuleRegistry::builtin();
    let compiled =
        compile_live(&studio.project, &mut studio.store(BUDGET), &registry, RATE).unwrap();
    assert_eq!(fades_of(&compiled.plan.buses()[0].clips[0]), (0, 480));
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
    engine.play().unwrap();
    engine
        .launcher(LauncherAction::Scene(0), LaunchTiming::Immediate)
        .unwrap();
    let mut heard = vec![0.0; 1_000 * 2];
    processor.process(&mut heard);
    assert_eq!(heard[2], 0.5);
    assert_eq!(heard[2 * (999 - 192)], 0.5);
    assert_eq!(heard[2 * (999 - 96)], 0.25);
    assert_eq!(heard[2 * 999], 0.0);
}

#[test]
fn splitting_a_contiguous_audio_run_keeps_the_on_demand_export_byte_for_byte() {
    for (rate, half) in [(48_000, 1_600), (44_100, 1_470)] {
        let mut studio = Studio::new();
        studio.run(Command::SetEdgeFades(ON_DEMAND));
        let mut samples = vec![0.5; 2 * half + 2];
        samples[1] = 0.0;
        let asset = studio.float("continuous.wav", &samples, 1, rate);
        let track = studio.track();
        let clip = studio.clip(track, asset, 0, 1, (2 * half) as i64);
        let (before, report) = export_faded_ok(&studio, rate, &float_settings());
        assert!(report.diagnostics.is_empty());
        assert_eq!(decode(&before).1[2 * (half - 1)..2 * (half + 1)], [0.5; 4]);
        studio.run(Command::Batch(vec![
            Command::TrimClip {
                id: clip,
                start: Tick::ZERO,
                source_offset: 1,
                source_frames: half as i64,
            },
            Command::AddClip {
                track,
                asset,
                start: Tick(64),
                source_offset: half as i64 + 1,
                source_frames: half as i64,
            },
        ]));
        let (after, report) = export_faded_ok(&studio, rate, &float_settings());
        assert!(report.diagnostics.is_empty());
        assert!(before == after, "{rate} Hz");
    }
}
