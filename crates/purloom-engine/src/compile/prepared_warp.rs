use std::sync::Arc;

use purloom_audio_io::{AssetStore, Pcm, StretchFailure};
use purloom_core::{
    ClipCopyMode, ClipId, ClipMixProps, ClipWarpSpec, Command, LauncherSlot, Project, Tick,
    WarpPin, WarpStretchMode,
};

use crate::launcher::Content;
use crate::{compile_live, Compiled, DiagnosticKind, ModuleRegistry, Severity, Subject};

const RATE: u32 = 48_000;
const SOURCE: u64 = 4_800;

fn spec(end: i64) -> ClipWarpSpec {
    ClipWarpSpec {
        mode: WarpStretchMode::RePitch,
        pins: [(0, 0), (1_025, 62), (SOURCE, end)]
            .map(|(source_frame, t)| WarpPin {
                source_frame,
                song_tick: Tick(t),
                locked: true,
            })
            .to_vec(),
    }
}

fn load(store: &mut AssetStore, rate: u32, factor: f32) {
    let n = rate as usize / 10;
    let data = (0..n).map(|i| factor * (i % 128) as f32 / 128.0).collect();
    store.insert_synthetic(&"a".repeat(64), rate, Pcm::new(1, data).unwrap());
}

fn fixture(n: u32) -> (Project, AssetStore, ClipId) {
    let mut project = Project::new();
    let track = project.add_track("slices").unwrap();
    let asset = project
        .add_asset("audio/slices.wav", "a".repeat(64), 1, RATE, SOURCE as i64)
        .unwrap();
    let source = project
        .add_clip(track, asset, Tick(0), 0, SOURCE as i64)
        .unwrap();
    project.set_clip_warp_spec(source, Some(spec(192))).unwrap();
    for scene in 0..n {
        let slot = LauncherSlot { scene, track };
        project
            .apply(Command::CopyToLauncherMode {
                clip: source,
                slot,
                mode: ClipCopyMode::Link,
            })
            .unwrap();
    }
    let clip = project.launcher_slots()[&LauncherSlot { scene: 0, track }].id();
    project.apply(Command::RemoveClip { id: source }).unwrap();
    let mut store = AssetStore::new(Default::default(), 1 << 20);
    load(&mut store, RATE, 1.);
    (project, store, clip)
}

fn compile(project: &Project, store: &mut AssetStore, rate: u32) -> Compiled {
    let compiled = compile_live(project, store, &ModuleRegistry::builtin(), rate).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    compiled
}

fn pcm(plan: &Compiled, index: usize) -> &Arc<Pcm> {
    let Content::Audio(clip) = &plan.plan.buses()[0].launcher.slots()[index].content else {
        panic!("expected playable audio");
    };
    &clip.clip.pcm
}

#[test]
fn redundant_links_and_gain_changes_reuse_only_live_rendered_samples() {
    let (mut project, mut store, clip) = fixture(8);
    let first = compile(&project, &mut store, RATE);
    let original = pcm(&first, 0);
    for i in 1..8 {
        assert!(Arc::ptr_eq(pcm(&first, i), original));
    }
    project
        .set_clip_mix_props(
            clip,
            Some(ClipMixProps {
                gain_db: -2.,
                fade_in_ticks: Tick(3),
                ..Default::default()
            }),
        )
        .unwrap();
    let next = compile(&project, &mut store, RATE);
    assert!(Arc::ptr_eq(pcm(&next, 0), original));
    let weak = Arc::downgrade(original);
    drop(first);
    assert!(weak.upgrade().is_some());
    drop(next);
    assert!(weak.upgrade().is_none());
    let rebuilt = compile(&project, &mut store, RATE);
    assert_ne!(Arc::as_ptr(pcm(&rebuilt, 0)), weak.as_ptr());
}

#[test]
fn prepared_audio_cannot_cross_sources_rates_or_playback_edits() {
    let (mut project, mut store, clip) = fixture(1);
    let first = compile(&project, &mut store, RATE);
    let original = pcm(&first, 0);
    let mut different = spec(192);
    different.pins[1].song_tick = Tick(91);
    project.set_clip_warp_spec(clip, Some(different)).unwrap();
    let changed = compile(&project, &mut store, RATE);
    assert_ne!(pcm(&changed, 0), original);
    project.set_clip_warp_spec(clip, Some(spec(192))).unwrap();
    for props in [
        ClipMixProps {
            pitch_semitones: 4.,
            ..Default::default()
        },
        ClipMixProps {
            reverse: true,
            ..Default::default()
        },
        ClipMixProps {
            loop_enabled: true,
            loop_length_ticks: Some(Tick(40)),
            ..Default::default()
        },
    ] {
        project.set_clip_mix_props(clip, Some(props)).unwrap();
        let modified = compile(&project, &mut store, RATE);
        assert_ne!(pcm(&modified, 0), original);
    }
    project.set_clip_mix_props(clip, None).unwrap();
    load(&mut store, 44_100, 1.);
    let resampled = compile(&project, &mut store, 44_100);
    assert_eq!(pcm(&resampled, 0).frames, 4_410);
    let old_rate = compile(&project, &mut store, RATE);
    assert!(Arc::ptr_eq(pcm(&old_rate, 0), original));
    load(&mut store, RATE, -1.);
    let replaced = compile(&project, &mut store, RATE);
    assert_ne!(pcm(&replaced, 0), original);
    assert_eq!(pcm(&replaced, 0).samples[44], -original.samples[44]);
}

#[test]
fn oversized_warp_is_diagnosed_at_the_slot_and_never_plays_dry() {
    let (mut project, mut store, clip) = fixture(2);
    project
        .set_clip_warp_spec(clip, Some(spec(300_000)))
        .unwrap();
    let compiled = compile_live(&project, &mut store, &ModuleRegistry::builtin(), RATE).unwrap();
    assert_eq!(compiled.diagnostics.len(), 1, "{:?}", compiled.diagnostics);
    let note = &compiled.diagnostics[0];
    assert_eq!(note.subject, Subject::Clip(clip));
    assert_eq!(note.kind.severity(), Severity::Error);
    assert!(matches!(
        note.kind,
        DiagnosticKind::Stretch(StretchFailure::PcmBudget { .. })
    ));
    let slots = compiled.plan.buses()[0].launcher.slots();
    assert_eq!(slots[0].length, 7_500_000);
    assert!(matches!(slots[0].content, Content::Silent));
    assert!(matches!(slots[1].content, Content::Audio(_)));
}

#[test]
fn reversed_warp_evaluates_edge_fades_at_the_audible_ends() {
    use purloom_core::{EdgeFadeMode, EdgeFades};
    let (mut project, mut store, clip) = fixture(1);
    project
        .apply(Command::SetEdgeFades(EdgeFades {
            length_us: 20_000,
            mode: EdgeFadeMode::OnDemand,
        }))
        .unwrap();
    let samples = (0..SOURCE).map(|i| i as f32 / 6000.).collect();
    store.insert_synthetic(&"a".repeat(64), RATE, Pcm::new(1, samples).unwrap());
    let props = ClipMixProps {
        reverse: true,
        ..Default::default()
    };
    project.set_clip_mix_props(clip, Some(props)).unwrap();
    for (fade, expected) in [(0, 192), (3, 75)] {
        project
            .set_clip_mix_props(
                clip,
                Some(ClipMixProps {
                    fade_in_ticks: Tick(fade),
                    ..props
                }),
            )
            .unwrap();
        let plan = compile(&project, &mut store, RATE);
        let Content::Audio(audio) = &plan.plan.buses()[0].launcher.slots()[0].content else {
            panic!("missing warp");
        };
        let audio = &audio.clip;
        assert!(audio.pcm.samples[0] > 0.7);
        assert!(audio.pcm.samples.last().unwrap().abs() < 1. / 4096.);
        assert_eq!((audio.fade_in, audio.fade_out), (expected, 0));
    }
}

#[test]
fn a_warped_take_and_its_disjoint_picks_share_the_live_slot_render() {
    use purloom_core::LaneId;

    let (mut p, mut store, slot_clip) = fixture(1);
    let (&slot, _) = p.launcher_slots().first_key_value().unwrap();
    let track = slot.track;
    let source = ClipId(p.next_id());
    p.apply(Command::CopyToArrangerMode {
        slot,
        track,
        start: Tick(96),
        mode: ClipCopyMode::Link,
    })
    .unwrap();
    assert_ne!(source, slot_clip);
    let lane = LaneId(p.next_id());
    p.apply(Command::AddTakeLane {
        track,
        name: "Lane".into(),
    })
    .unwrap();
    p.apply(Command::SetCompRegion {
        take_lane: lane,
        active_ranges: vec![
            (Tick(96), Tick(144), source),
            (Tick(176), Tick(288), source),
        ],
    })
    .unwrap();
    let c = compile(&p, &mut store, RATE);
    let clips = &c.plan.buses()[0].clips;
    assert_eq!(clips.len(), 2);
    assert_eq!((clips[0].pcm_start, clips[1].pcm_start), (0, 2000));
    assert!(clips.iter().all(|clip| Arc::ptr_eq(&clip.pcm, pcm(&c, 0))));
    assert!(c.plan.buses()[0].warps.is_empty());

    p.set_clip_mix_props(
        source,
        Some(ClipMixProps {
            reverse: true,
            ..Default::default()
        }),
    )
    .unwrap();
    let changed = compile(&p, &mut store, RATE);
    assert!(Arc::ptr_eq(pcm(&c, 0), pcm(&changed, 0)));
    assert!(!Arc::ptr_eq(
        pcm(&c, 0),
        &changed.plan.buses()[0].clips[0].pcm
    ));
}
