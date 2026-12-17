mod alloc_common;
mod compile_common;

use alloc_common::heap_events_during;
use compile_common::{Studio, BUDGET};
use purloom_core::{
    open_project, save_atomic, ClipCopyMode, ClipId, ClipMixProps, ClipWarpSpec, Command,
    EdgeFades, LauncherSlot, Tick, WarpPin, WarpStretchMode,
};
use purloom_engine::{
    compile_live, Engine, EngineConfig, LaunchTiming, LauncherAction, ModuleRegistry,
};

fn map(at: i64) -> ClipWarpSpec {
    ClipWarpSpec {
        mode: WarpStretchMode::RePitch,
        pins: [(137, 0), (1737, 82), (4937, 192)]
            .map(|(source_frame, t)| WarpPin {
                source_frame,
                song_tick: Tick(at + t),
                locked: true,
            })
            .to_vec(),
    }
}

fn listen(studio: &Studio, rate: u32, start: usize, launch: Option<LauncherSlot>) -> Vec<u32> {
    let compiled = compile_live(
        &studio.project,
        &mut studio.store(BUDGET),
        &ModuleRegistry::builtin(),
        rate,
    )
    .unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(rate), compiled.plan).unwrap();
    engine.play().unwrap();
    if let Some(slot) = launch {
        engine
            .launcher(
                LauncherAction::Clip {
                    slot,
                    clip: studio.project.launcher_slots()[&slot].id(),
                },
                LaunchTiming::Immediate,
            )
            .unwrap();
    }
    let mut out = vec![f32::NAN; (start + rate as usize / 10) * 2];
    for part in out.chunks_mut(194) {
        assert_eq!(heap_events_during(|| processor.process(part)), 0);
    }
    let section = &out[start * 2..];
    assert!(section.iter().all(|x| x.is_finite()));
    assert!(section.iter().any(|x| x.abs() > 0.01));
    section.iter().map(|x| x.to_bits()).collect()
}

fn compare(rate: u32, mode: ClipCopyMode, kind: &str, x: &[u32], y: &[u32]) {
    assert_eq!(x.len(), y.len());
    let errors = x.iter().zip(y).filter(|(a, b)| a != b).count();
    if let Some(index) = x.iter().zip(y).position(|(a, b)| a != b) {
        panic!(
            "{mode:?} rate={rate} {kind} changed {errors} words; first {index}: {} to {}",
            f32::from_bits(x[index]),
            f32::from_bits(y[index])
        );
    }
}

#[test]
fn launched_and_returned_warp_matches_the_nonzero_arranger_position() {
    let mut s = Studio::new();
    s.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let track = s.track();
    let samples: Vec<_> = (0..5337_i32)
        .flat_map(|n| {
            let left = ((17 * n + 131) % 509 - 254) as f32 / 512.;
            let right = ((7 * n + 19) % 281 - 140) as f32 / 256.;
            [left, right]
        })
        .collect();
    let asset = s.float("groove.wav", &samples, 2, 48000);
    let source = s.clip(track, asset, 480, 137, 4800);
    s.run(Command::SetClipWarpSpec {
        clip: source,
        warp: Some(map(480)),
    });
    s.run(Command::SetClipMixProps {
        clip: source,
        props: Some(ClipMixProps {
            gain_db: -2.25,
            ..Default::default()
        }),
    });
    let baseline = s.project.snapshot();
    let slot = LauncherSlot { scene: 2, track };
    let path = s.dir.path().join("moved.purloom");
    for rate in [48000, 44100, 96000] {
        s.project = baseline.snapshot();
        let expected = listen(&s, rate, rate as usize / 4, None);
        s.project.set_clip_warp_spec(source, None).unwrap();
        let plain = listen(&s, rate, rate as usize / 4, None);
        assert!(expected.iter().zip(&plain).filter(|(a, b)| a != b).count() > expected.len() / 2);
        for mode in [ClipCopyMode::Copy, ClipCopyMode::Link] {
            s.project = baseline.snapshot();
            s.history = Default::default();
            s.run(Command::CopyToLauncherMode {
                clip: source,
                slot,
                mode,
            });
            let here = s.project.launcher_slots()[&slot].id();
            let back = ClipId(s.project.next_id());
            s.run(Command::CopyToArrangerMode {
                slot,
                track,
                start: Tick(1440),
                mode,
            });
            save_atomic(&s.project, &path).unwrap();
            s.project = open_project(&path).unwrap().project;
            let launched = listen(&s, rate, 0, Some(slot));
            let returned = listen(&s, rate, rate as usize * 3 / 4, None);
            compare(rate, mode, "slot", &expected, &launched);
            compare(rate, mode, "returned", &expected, &returned);
            assert_eq!(s.project.clip_warp_spec(here), Some(&map(0)));
            assert_eq!(s.project.clip_warp_spec(back), Some(&map(1440)));
        }
    }
}

#[test]
fn rejected_launcher_warp_cannot_starve_a_playable_slot_of_decode_budget() {
    use purloom_audio_io::StretchFailure;
    use purloom_engine::{DiagnosticKind, Subject};

    let mut s = Studio::new();
    let track = s.track();
    let first = LauncherSlot { scene: 0, track };
    let second = LauncherSlot { scene: 1, track };
    let a = s.float("oversize.wav", &vec![0.125; 4096], 1, 48_000);
    let b = s.float("playable.wav", &vec![0.25; 2048], 1, 48_000);
    let id = s.clip(track, a, 0, 0, 4096);
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: [(0, 0), (4096, 300_000)]
                .map(|(source_frame, tick)| WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .to_vec(),
        }),
    });
    s.run(Command::CopyToLauncher {
        clip: id,
        slot: first,
    });
    s.run(Command::RemoveClip { id });
    let id = s.clip(track, b, 0, 0, 2048);
    s.run(Command::CopyToLauncher {
        clip: id,
        slot: second,
    });
    s.run(Command::RemoveClip { id });

    let mut store = s.store(16 * 1024);
    let built = compile_live(&s.project, &mut store, &ModuleRegistry::builtin(), 48_000).unwrap();
    let rejected = s.project.launcher_slots()[&first].id();
    let playable = s.project.launcher_slots()[&second].id();
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(48_000), built.plan).unwrap();
    engine.play().unwrap();
    engine
        .launcher(
            LauncherAction::Clip {
                slot: second,
                clip: playable,
            },
            LaunchTiming::Immediate,
        )
        .unwrap();
    let mut out = [f32::NAN; 1024];
    assert_eq!(heap_events_during(|| processor.process(&mut out)), 0);
    assert!(out.iter().all(|v| v.is_finite()));
    assert!(out.iter().any(|v| v.abs() > 0.1), "{:?}", built.diagnostics);
    assert_eq!(built.diagnostics.len(), 1, "{:?}", built.diagnostics);
    assert_eq!(built.diagnostics[0].subject, Subject::Clip(rejected));
    assert!(matches!(
        built.diagnostics[0].kind,
        DiagnosticKind::Stretch(StretchFailure::PcmBudget { .. })
    ));
}

#[test]
fn live_warp_does_not_inherit_the_ordinary_stretch_ratio_limit_on_prepare() {
    let mut s = Studio::new();
    let track = s.track();
    let samples = (0..4800)
        .map(|i| (i as f32 - 1800.) / 4000.)
        .collect::<Vec<_>>();
    let asset = s.float("three-to-one.wav", &samples, 1, 48_000);
    let id = s.clip(track, asset, 480, 0, 4800);
    s.run(Command::SetClipStretch {
        id,
        length: Some(Tick(576)),
    });
    s.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: Vec::new(),
        }),
    });
    let expected = listen(&s, 48_000, 12_000, None);
    let slot = LauncherSlot { track, scene: 2 };
    s.run(Command::CopyToLauncher { clip: id, slot });
    s.run(Command::RemoveClip { id });
    let launched = listen(&s, 48_000, 0, Some(slot));
    compare(
        48_000,
        ClipCopyMode::Copy,
        "active stretch",
        &expected,
        &launched,
    );
}

#[test]
fn a_launcher_analysis_cannot_displace_a_slot_that_needs_only_the_original_audio() {
    let mut s = Studio::new();
    let track = s.track();
    for (scene, frames) in [(0, 4096), (1, 2048)] {
        let asset = s.float(
            &format!("scene-{scene}.wav"),
            &vec![0.25; frames],
            1,
            48_000,
        );
        let id = s.clip(track, asset, 0, 0, frames as i64);
        if scene == 0 {
            s.run(Command::SetClipWarpSpec {
                clip: id,
                warp: Some(ClipWarpSpec {
                    mode: WarpStretchMode::Monophonic,
                    pins: Vec::new(),
                }),
            });
        }
        s.run(Command::CopyToLauncher {
            clip: id,
            slot: LauncherSlot { scene, track },
        });
        s.run(Command::RemoveClip { id });
    }
    let mut store = s.store(16 * 1024);
    let built = compile_live(&s.project, &mut store, &ModuleRegistry::builtin(), 48_000).unwrap();
    let slot = LauncherSlot { scene: 1, track };
    let (mut engine, mut proc) = Engine::new(EngineConfig::new(48_000), built.plan).unwrap();
    engine.play().unwrap();
    engine
        .launcher(
            LauncherAction::Clip {
                slot,
                clip: s.project.launcher_slots()[&slot].id(),
            },
            LaunchTiming::Immediate,
        )
        .unwrap();
    let mut out = [f32::NAN; 1024];
    assert_eq!(heap_events_during(|| proc.process(&mut out)), 0);
    assert!(out.iter().all(|x| x.is_finite()));
    assert!(out.iter().any(|x| x.abs() > 0.1), "{:?}", built.diagnostics);
    assert_eq!(built.diagnostics.len(), 1);
}
