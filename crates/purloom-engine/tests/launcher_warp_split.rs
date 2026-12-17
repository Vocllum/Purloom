mod alloc_common;
mod compile_common;

use alloc_common::heap_events_during;
use compile_common::{Studio, BUDGET};
use purloom_audio_io::{AssetStore, StretchFailure};
use purloom_core::{
    ClipCopyMode, ClipId, ClipMixProps, ClipWarpSpec, Command, EdgeFadeMode, EdgeFades, LaneId,
    LauncherSlot, Tick, WarpPin, WarpStretchMode,
};
use purloom_engine::{
    compile_live, Compiled, DiagnosticKind, Engine, EngineConfig, LaunchTiming, LauncherAction,
    ModuleRegistry, Processor, Subject,
};

const RATE: u32 = 48_000;
const SOURCE: i64 = 4_000;
const PREFIX_TICK: i64 = 120_001;
const SLOT_TICK: i64 = 160_000;
const PREFIX: usize = 25 * PREFIX_TICK as usize;
const LENGTH: usize = 25 * SLOT_TICK as usize;
const LIMIT: u64 = 48 << 20;

struct Piece {
    studio: Studio,
    slot: LauncherSlot,
    slot_clip: ClipId,
    lane: LaneId,
}

fn spec(mode: WarpStretchMode, ticks: i64) -> ClipWarpSpec {
    let pins = [
        (0, 0),
        (1_343, 53_901.min(ticks / 2)),
        (SOURCE as u64, ticks),
    ]
    .map(|(source_frame, tick)| WarpPin {
        source_frame,
        song_tick: Tick(tick),
        locked: true,
    })
    .to_vec();
    ClipWarpSpec { mode, pins }
}

fn select(studio: &mut Studio, clip: ClipId, ticks: i64) -> LaneId {
    let lane = LaneId(studio.project.next_id());
    studio.run(Command::AddTakeLane {
        track: studio.project.clips()[&clip].track,
        name: "Take".into(),
    });
    studio.run(Command::SetTakeLaneSourceClip {
        id: lane,
        source_clip: Some(clip),
    });
    studio.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![(Tick(0), Tick(ticks), clip)],
    });
    lane
}

impl Piece {
    fn new() -> Self {
        let mut studio = Studio::new();
        studio.run(Command::SetEdgeFades(EdgeFades {
            length_us: 3_000,
            mode: EdgeFadeMode::OnDemand,
        }));
        let track = studio.track();
        let samples: Vec<_> = (0..SOURCE)
            .flat_map(|i| {
                [
                    ((i * 19 + 5) % 353) as f32 / 512. + 0.03125,
                    ((i * 23 + 17) % 391) as f32 / 512. + 0.015625,
                ]
            })
            .collect();
        let asset = studio.float("shared.wav", &samples, 2, RATE);
        let source = studio.clip(track, asset, 0, 0, SOURCE);
        studio.run(Command::SetClipWarpSpec {
            clip: source,
            warp: Some(spec(WarpStretchMode::RePitch, SLOT_TICK)),
        });
        let slot = LauncherSlot { scene: 0, track };
        studio.run(Command::CopyToLauncherMode {
            clip: source,
            slot,
            mode: ClipCopyMode::Link,
        });
        let slot_clip = studio.project.launcher_slots()[&slot].id();
        studio.run(Command::SetClipMixProps {
            clip: slot_clip,
            props: Some(Self::mix(false)),
        });
        let lane = select(&mut studio, source, PREFIX_TICK);
        Self {
            studio,
            slot,
            slot_clip,
            lane,
        }
    }

    fn mix(muted: bool) -> ClipMixProps {
        ClipMixProps {
            muted,
            gain_db: -2.25,
            fade_in_ticks: Tick(19),
            fade_out_ticks: Tick(50_000),
            fade_in_curve: -0.35,
            fade_out_curve: 0.41,
            ..Default::default()
        }
    }

    fn plan(&self, store: &mut AssetStore) -> Compiled {
        self.compile(&self.studio.project, store)
    }

    fn compile(&self, project: &purloom_core::Project, store: &mut AssetStore) -> Compiled {
        compile_live(project, store, &ModuleRegistry::builtin(), RATE).unwrap()
    }

    fn start(&self, compiled: Compiled) -> (Engine, Processor) {
        let (mut engine, processor) = Engine::new(EngineConfig::new(RATE), compiled.plan).unwrap();
        engine.play().unwrap();
        engine
            .launcher(
                LauncherAction::Clip {
                    slot: self.slot,
                    clip: self.slot_clip,
                },
                LaunchTiming::Immediate,
            )
            .unwrap();
        (engine, processor)
    }
}

#[test]
fn linked_long_slot_plays_both_sides_of_the_shared_prefix() {
    let f = Piece::new();
    let mut store = f.studio.store(BUDGET);
    let c = f.plan(&mut store);
    assert_eq!(c.plan.buses()[0].clips[0].frames, PREFIX as u64);
    assert_eq!(
        c.plan.buses()[0].clips[0].pcm.available_frames(),
        PREFIX as u64
    );
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);

    let mut reference = f.studio.project.snapshot();
    reference
        .apply(Command::RemoveTakeLane { id: f.lane })
        .unwrap();
    let mut reference_store = f.studio.store(BUDGET);
    let full = f.compile(&reference, &mut reference_store);
    assert!(full.diagnostics.is_empty(), "{:?}", full.diagnostics);

    let (mut engine, mut processor) = f.start(c);
    let (mut reference_engine, mut reference_processor) = f.start(full);
    let mut frame = 0;
    let mut compare = |a: &mut Processor, b: &mut Processor, count| {
        let result = compare_pcm(a, b, frame, count);
        frame += count;
        result
    };

    assert!(compare(
        &mut processor,
        &mut reference_processor,
        PREFIX - 25
    ));
    assert!(compare(&mut processor, &mut reference_processor, 157));
    assert!(compare(
        &mut processor,
        &mut reference_processor,
        LENGTH - 132 - 57
    ));

    let mut edited = f.studio.project.snapshot();
    edited
        .set_clip_mix_props(f.slot_clip, Some(Piece::mix(true)))
        .unwrap();
    reference
        .set_clip_mix_props(f.slot_clip, Some(Piece::mix(true)))
        .unwrap();
    let silent = f.compile(&edited, &mut store);
    let silent_full = f.compile(&reference, &mut reference_store);
    assert!(silent.diagnostics.is_empty() && silent_full.diagnostics.is_empty());
    engine.swap_plan(silent.plan).unwrap();
    reference_engine.swap_plan(silent_full.plan).unwrap();
    assert!(compare(&mut processor, &mut reference_processor, 512));
    assert!(!compare(&mut processor, &mut reference_processor, 37));
    engine.collect_retired();
    reference_engine.collect_retired();

    reference
        .set_clip_mix_props(f.slot_clip, Some(Piece::mix(false)))
        .unwrap();
    let live = f.plan(&mut store);
    let live_full = f.compile(&reference, &mut reference_store);
    assert!(live.diagnostics.is_empty() && live_full.diagnostics.is_empty());
    engine.swap_plan(live.plan).unwrap();
    reference_engine.swap_plan(live_full.plan).unwrap();
    assert!(compare(&mut processor, &mut reference_processor, 713));
    assert_eq!(frame, LENGTH + PREFIX + 1_205);
    engine.collect_retired();
    reference_engine.collect_retired();
}

fn compare_pcm(a: &mut Processor, b: &mut Processor, start: usize, count: usize) -> bool {
    const BLOCK: usize = 239;
    let (mut left, mut right) = ([0.0; 2 * BLOCK], [0.0; 2 * BLOCK]);
    let mut non_silent = false;
    let mut done = 0;
    while done < count {
        let n = (count - done).min(BLOCK);
        let l = &mut left[..2 * n];
        let r = &mut right[..2 * n];
        l.fill(f32::NAN);
        r.fill(f32::NAN);
        let heaps = heap_events_during(|| a.process(l));
        assert_eq!(heaps, 0, "split callback at {}", start + done);
        assert_eq!(heap_events_during(|| b.process(r)), 0);
        if let Some(i) = l
            .iter()
            .zip(r.iter())
            .position(|(x, y)| !x.is_finite() || x.to_bits() != y.to_bits())
        {
            panic!(
                "slot frame {} channel {}: {:?} != {:?}",
                start + done + i / 2,
                i % 2,
                l[i],
                r[i]
            );
        }
        non_silent |= l.iter().any(|x| x.abs() > 0.001);
        done += n;
    }
    non_silent
}

#[test]
fn another_tracks_active_take_is_admitted_before_the_launcher_tail() {
    let mut f = Piece::new();
    let track = f.studio.track();
    let asset = f
        .studio
        .float("second.wav", &vec![0.25; SOURCE as usize], 1, RATE);
    let id = f.studio.clip(track, asset, 0, 0, SOURCE);
    f.studio.run(Command::SetClipWarpSpec {
        clip: id,
        warp: Some(spec(WarpStretchMode::RePitch, 100_000)),
    });
    select(&mut f.studio, id, 100_000);
    let c = f.plan(&mut f.studio.store(BUDGET));
    assert_eq!(c.plan.buses().len(), 2);
    assert_eq!(c.plan.buses()[0].clips[0].frames, PREFIX as u64);
    assert_eq!(c.plan.buses()[1].clips[0].frames, 2_500_000);
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    assert_eq!(c.diagnostics[0].subject, Subject::Clip(f.slot_clip));
    assert_eq!(
        c.diagnostics[0].kind,
        DiagnosticKind::Stretch(StretchFailure::PcmBudget {
            needed: 52_000_000,
            limit: LIMIT,
        })
    );
}

#[test]
fn the_tail_does_not_displace_another_tracks_normal_warp_slot() {
    let mut f = Piece::new();
    let track = f.studio.track();
    let samples = vec![0.25; SOURCE as usize];
    let asset = f.studio.float("another-slot.wav", &samples, 1, RATE);
    let origin = f.studio.clip(track, asset, 0, 0, SOURCE);
    f.studio.run(Command::SetClipWarpSpec {
        clip: origin,
        warp: Some(spec(WarpStretchMode::RePitch, 100_000)),
    });
    let slot = LauncherSlot { scene: 0, track };
    f.studio.run(Command::CopyToLauncherMode {
        clip: origin,
        slot,
        mode: ClipCopyMode::Link,
    });
    let slot_clip = f.studio.project.launcher_slots()[&slot].id();
    f.studio.run(Command::RemoveClip { id: origin });
    let c = f.plan(&mut f.studio.store(BUDGET));
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    assert_eq!(c.diagnostics[0].subject, Subject::Clip(f.slot_clip));
    let (mut engine, mut proc) = Engine::new(EngineConfig::new(RATE), c.plan).unwrap();
    engine.play().unwrap();
    engine
        .launcher(LauncherAction::Stop(f.slot.track), LaunchTiming::Immediate)
        .unwrap();
    engine
        .launcher(
            LauncherAction::Clip {
                slot,
                clip: slot_clip,
            },
            LaunchTiming::Immediate,
        )
        .unwrap();
    let mut output = [0.0; 512];
    assert_eq!(heap_events_during(|| proc.process(&mut output)), 0);
    assert!(output[300..]
        .iter()
        .all(|v| v.to_bits() == 0.25_f32.to_bits()));
}

#[test]
fn mismatched_mapping_pitch_or_loop_cannot_borrow_the_arranger_prefix() {
    let mut f = Piece::new();
    let mut store = f.studio.store(BUDGET);
    let mut changed = spec(WarpStretchMode::RePitch, SLOT_TICK);
    changed.pins[1].song_tick.0 += 5;
    f.studio.run(Command::SetClipWarpSpec {
        clip: f.slot_clip,
        warp: Some(changed),
    });
    assert_rejected(&f, &mut store);
    f.studio.run(Command::SetClipWarpSpec {
        clip: f.slot_clip,
        warp: Some(spec(WarpStretchMode::RePitch, SLOT_TICK)),
    });

    for mix in [
        ClipMixProps {
            pitch_semitones: 1.25,
            ..Piece::mix(false)
        },
        ClipMixProps {
            loop_enabled: true,
            loop_length_ticks: Some(Tick(80_000)),
            ..Piece::mix(false)
        },
    ] {
        f.studio.run(Command::SetClipMixProps {
            clip: f.slot_clip,
            props: Some(mix),
        });
        assert_rejected(&f, &mut store);
    }
}

fn assert_rejected(f: &Piece, store: &mut AssetStore) {
    let c = f.plan(store);
    assert_eq!(c.plan.buses()[0].clips[0].frames, PREFIX as u64);
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    assert_eq!(c.diagnostics[0].subject, Subject::Clip(f.slot_clip));
    assert_eq!(
        c.diagnostics[0].kind,
        DiagnosticKind::Stretch(StretchFailure::PcmBudget {
            needed: 8 * (PREFIX + LENGTH) as u64,
            limit: LIMIT,
        })
    );
}
