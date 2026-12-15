mod alloc_common;
mod compile_common;

use alloc_common::heap_events_during;
use compile_common::{constant_stereo, Studio, BUDGET};
use purloom_core::{ClipId, ClipMixProps, Command, EdgeFades, LauncherSlot, TrackId, TrackKind};
use purloom_engine::{
    compile_live, Engine, EngineConfig, LaunchTiming, LauncherAction, LauncherSource,
    ModuleRegistry, Processor, RenderPlan,
};

const RATE: u32 = 48_000;
const PERIOD: usize = 433;
const FADE: usize = 480;
const HOLD: usize = 650;
const FAST: usize = 37;
const WARM: usize = 2 * PERIOD + 410;
const NEIGHBOR: f32 = 0.125;
const ARRANGER: f32 = 0.625;
const EPS: f32 = 0.000_006;

fn phase(frame: usize) -> f32 {
    0.25 + (frame % PERIOD) as f32 / 4096.0
}

struct Piece {
    studio: Studio,
    track: TrackId,
    slot: LauncherSlot,
    clip: ClipId,
    other: LauncherSlot,
}

impl Piece {
    fn new(routed: bool) -> Self {
        let mut studio = Studio::new();
        studio.run(Command::SetEdgeFades(EdgeFades {
            length_us: 0,
            ..EdgeFades::LEGACY
        }));
        let neighbor = studio.track();
        let track = if routed {
            let group = TrackId(studio.project.next_id());
            studio.run(Command::AddTrackWithKind {
                name: "Launcher group".into(),
                kind: TrackKind::Group,
                parent_group: None,
            });
            studio.run(Command::SetTrackParent {
                id: neighbor,
                parent: Some(group),
            });
            group
        } else {
            studio.track()
        };

        let wav: Vec<f32> = (0..PERIOD).flat_map(|n| [phase(n), 0.0]).collect();
        let asset = studio.float("slot.wav", &wav, 2, RATE);
        let original = studio.clip(track, asset, 20_000, 0, PERIOD as i64);
        let slot = LauncherSlot { track, scene: 2 };
        studio.run(Command::CopyToLauncher {
            clip: original,
            slot,
        });
        let clip = studio.project.launcher_slots()[&slot].id();

        let other = LauncherSlot { track, scene: 9 };
        let next = studio.float(
            "alternate.wav",
            &constant_stereo(0.0625, 0.0, PERIOD),
            2,
            RATE,
        );
        let alternate = studio.clip(track, next, 21_000, 0, PERIOD as i64);
        studio.run(Command::CopyToLauncher {
            clip: alternate,
            slot: other,
        });

        let fallback = studio.float(
            "arranger.wav",
            &constant_stereo(ARRANGER, 0.0, 8192),
            2,
            RATE,
        );
        studio.clip(track, fallback, 0, 0, 8192);
        let incoming = studio.float(
            "neighbor.wav",
            &constant_stereo(0.0, NEIGHBOR, 8192),
            2,
            RATE,
        );
        studio.clip(neighbor, incoming, 0, 0, 8192);
        Self {
            studio,
            track,
            slot,
            clip,
            other,
        }
    }

    fn plan(&self) -> RenderPlan {
        let result = compile_live(
            &self.studio.project,
            &mut self.studio.store(BUDGET),
            &ModuleRegistry::builtin(),
            RATE,
        )
        .unwrap();
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        result.plan
    }

    fn muting(&mut self, muted: bool) {
        self.studio.run(Command::SetClipMixProps {
            clip: self.clip,
            props: muted.then_some(ClipMixProps {
                muted: true,
                ..ClipMixProps::default()
            }),
        });
    }

    fn begin(&self) -> (Engine, Processor) {
        let (mut engine, processor) = Engine::new(EngineConfig::new(RATE), self.plan()).unwrap();
        engine.set_loop(Some(113..1_021)).unwrap();
        engine.play().unwrap();
        engine
            .launcher(
                LauncherAction::Clip {
                    slot: self.slot,
                    clip: self.clip,
                },
                LaunchTiming::Immediate,
            )
            .unwrap();
        (engine, processor)
    }

    fn other(&self) -> LauncherAction {
        LauncherAction::Clip {
            slot: self.other,
            clip: self.studio.project.launcher_slots()[&self.other].id(),
        }
    }

    fn replace(&self, engine: &mut Engine) {
        engine.swap_plan(self.plan()).unwrap();
    }
}

fn process(processor: &mut Processor, output: &mut [f32], block: usize) {
    for chunk in output.chunks_mut(block * 2) {
        assert_eq!(heap_events_during(|| processor.process(chunk)), 0);
    }
}

fn segment(engine: &mut Engine, processor: &mut Processor, len: usize, block: usize) -> Vec<f32> {
    let mut out = vec![f32::NAN; len * 2];
    process(processor, &mut out, block);
    engine.collect_retired();
    out
}

fn run_mute_sequence(block: usize, routed: bool) -> Vec<f32> {
    let mut piece = Piece::new(routed);
    let (mut engine, mut processor) = piece.begin();
    let mut out = segment(&mut engine, &mut processor, WARM, block);
    for (muted, frames) in [
        (true, 73),
        (true, HOLD - 73),
        (false, HOLD),
        (true, FAST),
        (false, HOLD),
    ] {
        piece.muting(muted);
        piece.replace(&mut engine);
        out.extend(segment(&mut engine, &mut processor, frames, block));
    }
    out
}

#[test]
fn launcher_mute_keeps_phase_across_loop_wraps_and_never_attenuates_incoming_audio() {
    fn ramp(n: usize, from: f32, to: f32) -> f32 {
        from + (to - from) * ((n + 1).min(FADE) as f32 / FADE as f32)
    }
    for routed in [false, true] {
        let out = run_mute_sequence(17, routed);
        let wider = run_mute_sequence(257, routed);
        assert_eq!(out, wider);
        for (frame, lr) in out.chunks_exact(2).enumerate() {
            let gain = if frame < WARM {
                1.0
            } else if frame < WARM + HOLD {
                ramp(frame - WARM, 1.0, 0.0)
            } else if frame < WARM + 2 * HOLD {
                ramp(frame - WARM - HOLD, 0.0, 1.0)
            } else if frame < WARM + 2 * HOLD + FAST {
                ramp(frame - WARM - 2 * HOLD, 1.0, 0.0)
            } else {
                ramp(
                    frame - WARM - 2 * HOLD - FAST,
                    ramp(FAST - 1, 1.0, 0.0),
                    1.0,
                )
            };
            let wants = phase(frame) * gain;
            assert!(
                (lr[0] - wants).abs() < EPS,
                "frame {frame}, routed={routed}: played {} instead of {wants}",
                lr[0]
            );
            assert_eq!(lr[1], NEIGHBOR, "frame {frame}, routed={routed}");
        }
    }
}

#[test]
fn launcher_outgoing_mute_audio_cannot_cross_stop_seek_scene_return_or_missing_media() {
    for transition in 0..7 {
        let mut piece = Piece::new(false);
        let (mut engine, mut processor) = piece.begin();
        let _ = segment(&mut engine, &mut processor, WARM, 257);
        piece.muting(true);
        piece.replace(&mut engine);
        let _ = segment(&mut engine, &mut processor, 17, 17);
        let left = match transition {
            0 => {
                engine.stop().unwrap();
                let halted = segment(&mut engine, &mut processor, 17, 17);
                assert!(halted.iter().all(|sample| *sample == 0.0));
                engine.play().unwrap();
                0.0
            }
            1 => {
                engine.seek(491).unwrap();
                0.0
            }
            2 => {
                engine
                    .launcher(piece.other(), LaunchTiming::Immediate)
                    .unwrap();
                0.0625
            }
            3 => {
                engine
                    .launcher(LauncherAction::Stop(piece.track), LaunchTiming::Immediate)
                    .unwrap();
                0.0
            }
            4 => {
                engine
                    .launcher(
                        LauncherAction::ReturnToArranger(piece.track),
                        LaunchTiming::Immediate,
                    )
                    .unwrap();
                ARRANGER
            }
            5 => {
                std::fs::remove_file(piece.studio.dir.path().join("slot.wav")).unwrap();
                piece.muting(false);
                let failed = compile_live(
                    &piece.studio.project,
                    &mut piece.studio.store(BUDGET),
                    &ModuleRegistry::builtin(),
                    RATE,
                )
                .unwrap();
                assert!(!failed.diagnostics.is_empty());
                engine.swap_plan(failed.plan).unwrap();
                0.0
            }
            _ => {
                piece
                    .studio
                    .run(Command::ClearLauncherSlot { slot: piece.slot });
                let replacement = piece.plan();
                let report = std::sync::Arc::clone(
                    replacement
                        .buses()
                        .iter()
                        .find(|bus| bus.id == piece.track.0)
                        .unwrap()
                        .launcher_report()
                        .unwrap(),
                );
                engine.swap_plan(replacement).unwrap();
                assert_eq!(heap_events_during(|| processor.process(&mut [])), 0);
                assert_eq!(report.state().source, LauncherSource::Stopped);
                0.0
            }
        };
        let stereo = segment(&mut engine, &mut processor, 257, 257);
        assert!(
            stereo.chunks_exact(2).all(|lr| lr == [left, NEIGHBOR]),
            "transition {transition}"
        );
    }
}

#[test]
fn swapping_the_plan_after_seek_before_more_audio_does_not_borrow_a_source_for_mute() {
    let mut piece = Piece::new(false);
    let (mut engine, mut processor) = piece.begin();
    let _ = segment(&mut engine, &mut processor, WARM, 17);
    engine.seek(513).unwrap();
    piece.muting(true);
    piece.replace(&mut engine);
    let first = segment(&mut engine, &mut processor, 257, 257);
    assert!(first.chunks_exact(2).all(|lr| lr == [0., NEIGHBOR]));
}
