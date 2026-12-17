use super::*;
use purloom_core::{AssetId, LauncherSlot, TrackId};
use purloom_engine::{LaunchTiming, LauncherAction, MAX_OVERLAP};

const RATE: u32 = 48_000;
const CACHE_SLOTS: usize = 1_024;
const SLICE: usize = 100;
const NORMAL: f32 = 0.375;

fn plain_stretch(s: &mut Studio, track: TrackId) -> ClipId {
    let source = s.float("ordinary.wav", &[NORMAL; 4800], 1, RATE);
    let clip = s.clip(track, source, 0, 0, 4800);
    s.run(Command::SetClipStretch {
        id: clip,
        length: Some(Tick(240)),
    });
    clip
}

fn short_swipes(s: &mut Studio, track: TrackId, asset: AssetId, first: usize, count: usize) {
    let mut active_ranges = Vec::with_capacity(count);
    for i in 0..count {
        let start = (i * 4) as i64;
        let id = s.clip(
            track,
            asset,
            start,
            ((i + first) * SLICE) as i64,
            SLICE as i64,
        );
        s.run(Command::SetClipWarpSpec {
            clip: id,
            warp: Some(ClipWarpSpec {
                mode: WarpStretchMode::RePitch,
                pins: Vec::new(),
            }),
        });
        active_ranges.push((Tick(start), Tick(start + 4), id));
    }
    let lane = LaneId(s.project.next_id());
    s.run(Command::AddTakeLane {
        track,
        name: "Selected swipes".to_owned(),
    });
    s.run(Command::SetCompRegion {
        take_lane: lane,
        active_ranges,
    });
}

fn distinct_source(s: &mut Studio) -> AssetId {
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = false;
    s.run(Command::SetProjectStudioFlags { flags });
    let raw: Vec<_> = (0..CACHE_SLOTS * SLICE)
        .map(|i| 0.125 + (i % 29) as f32 / 256.0)
        .collect();
    s.float("swipes.wav", &raw, 1, RATE)
}

fn cache_refuses_only_last_take(s: &Studio, compiled: &Compiled, track: TrackId, kept: usize) {
    let last = s.project.clips_on_track(track).last().unwrap().id;
    assert_eq!(compiled.diagnostics.len(), 1, "{:?}", compiled.diagnostics);
    let diagnostic = &compiled.diagnostics[0];
    assert_eq!(diagnostic.subject, Subject::Clip(last));
    assert_eq!(
        diagnostic.kind,
        DiagnosticKind::Stretch(StretchFailure::CacheBusy)
    );
    assert_eq!(diagnostic.kind.severity(), Severity::Error);
    assert_eq!(compiled.plan.buses()[0].clips.len(), kept);
}

fn assert_stretch(c: &Compiled, bus: usize, source: ClipId) {
    let rendered = &c.plan.buses()[bus].clips;
    assert!(
        !c.diagnostics
            .iter()
            .any(|d| d.subject == Subject::Clip(source)),
        "ordinary stretch rejected: {:?}",
        c.diagnostics
            .iter()
            .filter(|d| d.subject == Subject::Clip(source))
            .collect::<Vec<_>>()
    );
    assert_eq!(rendered.len(), 1, "ordinary stretch is missing");
    assert_eq!(rendered[0].frames, 6000);
    assert!((rendered[0].pcm.samples[1200] - NORMAL).abs() < 1e-6);
}

#[test]
fn future_discarded_overlap_must_not_silence_an_earlier_warp() {
    const SLOW_RATE: u32 = 8_000;
    let mut s = Studio::new();
    let first = s.track();
    let sample = s.float("audible.wav", &[0.25; 8000], 1, SLOW_RATE);
    let warp = s.clip(first, sample, 0, 0, 8000);
    s.run(Command::SetClipWarpSpec {
        clip: warp,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::Monophonic,
            pins: Vec::new(),
        }),
    });
    select(&mut s, warp, &[(-START, 960 - START)]);
    let alone = plan(&s, SLOW_RATE);
    assert!(alone.diagnostics.is_empty(), "{:?}", alone.diagnostics);
    assert_eq!(alone.plan.buses()[0].clips[0].frames, 4000);
    let crowded = s.track();
    for _ in 0..MAX_OVERLAP {
        s.clip(crowded, sample, 0, 0, 1000);
    }
    let large = s.float("discarded.wav", &vec![0.125; 336000 * 2], 2, SLOW_RATE);
    let unused = s.clip(crowded, large, 0, 0, 336000);
    s.run(Command::SetClipStretch {
        id: unused,
        length: Some(Tick(115200)),
    });
    let actual = plan(&s, SLOW_RATE);
    let expected_drop = DiagnosticKind::OverlapDepthExceeded;
    assert!(actual
        .diagnostics
        .iter()
        .any(|d| { d.subject == Subject::Clip(unused) && d.kind == expected_drop }));
    assert_eq!(actual.plan.buses()[1].clips.len(), MAX_OVERLAP);
    assert!(
        !actual
            .diagnostics
            .iter()
            .any(|d| d.subject == Subject::Clip(warp)),
        "discarded future layer suppressed an earlier audible warp: {:?}",
        actual.diagnostics
    );
    assert_eq!(
        actual.plan.buses()[0].clips[0].pcm.samples,
        alone.plan.buses()[0].clips[0].pcm.samples
    );
}

#[test]
fn warp_cache_entries_must_not_evict_a_later_arranger_stretch() {
    let mut s = Studio::new();
    let comp = s.track();
    let ordinary = s.track();
    let wanted = plain_stretch(&mut s, ordinary);
    let reference = plan(&s, RATE);
    assert_stretch(&reference, 1, wanted);
    let asset = distinct_source(&mut s);
    short_swipes(&mut s, comp, asset, 0, CACHE_SLOTS);
    let actual = plan(&s, RATE);
    assert_stretch(&actual, 1, wanted);
    cache_refuses_only_last_take(&s, &actual, comp, CACHE_SLOTS - 1);
    assert_eq!(
        actual.plan.buses()[1].clips[0].pcm.samples,
        reference.plan.buses()[1].clips[0].pcm.samples
    );
}

fn slot_samples(c: Compiled, slot: LauncherSlot, clip: ClipId) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), c.plan).unwrap();
    engine.play().unwrap();
    engine
        .launcher(LauncherAction::Clip { slot, clip }, LaunchTiming::Immediate)
        .unwrap();
    let mut buf = vec![f32::NAN; 1024];
    assert_eq!(heap_events_during(|| processor.process(&mut buf)), 0);
    assert!(buf.iter().all(|s| s.is_finite()));
    buf
}

#[test]
fn warp_cache_entries_must_not_evict_an_ordinary_launcher_stretch() {
    let mut s = Studio::new();
    let comp = s.track();
    s.mix(comp, 1.0, 0.0, true, false);
    let launcher = s.track();
    let source = plain_stretch(&mut s, launcher);
    let slot = LauncherSlot {
        scene: 0,
        track: launcher,
    };
    s.run(Command::CopyToLauncher { clip: source, slot });
    s.run(Command::RemoveClip { id: source });
    let clip = s.project.launcher_slots()[&slot].id();
    let reference = plan(&s, RATE);
    assert!(
        reference.diagnostics.is_empty(),
        "{:?}",
        reference.diagnostics
    );
    let golden = slot_samples(reference, slot, clip);
    assert!((golden[800] - NORMAL).abs() < 1e-6);
    let asset = distinct_source(&mut s);
    short_swipes(&mut s, comp, asset, 0, CACHE_SLOTS);
    let actual = plan(&s, RATE);
    assert!(
        !actual
            .diagnostics
            .iter()
            .any(|d| d.subject == Subject::Clip(clip)),
        "ordinary launcher stretch rejected: {:?}",
        actual
            .diagnostics
            .iter()
            .filter(|d| d.subject == Subject::Clip(clip))
            .collect::<Vec<_>>()
    );
    cache_refuses_only_last_take(&s, &actual, comp, CACHE_SLOTS - 1);
    assert_eq!(slot_samples(actual, slot, clip), golden);
}

#[test]
fn one_fresh_warp_must_not_take_the_last_slot_from_an_ordinary_stretch() {
    let mut s = Studio::new();
    let old_track = s.track();
    let asset = distinct_source(&mut s);
    short_swipes(&mut s, old_track, asset, 0, CACHE_SLOTS - 1);
    let mut store = s.store(BUDGET);
    let registry = ModuleRegistry::builtin();
    let old = compile_live(&s.project, &mut store, &registry, RATE).unwrap();
    assert!(old.diagnostics.is_empty(), "{:?}", old.diagnostics);
    assert_eq!(old.plan.buses()[0].clips.len(), CACHE_SLOTS - 1);
    let old_lane = s
        .project
        .take_lanes()
        .values()
        .find(|lane| lane.track == old_track)
        .unwrap()
        .id;
    s.run(Command::RemoveTakeLane { id: old_lane });
    let remove = s
        .project
        .clips_on_track(old_track)
        .map(|clip| Command::RemoveClip { id: clip.id })
        .collect();
    s.run(Command::Batch(remove));
    let ordinary = s.track();
    short_swipes(&mut s, old_track, asset, CACHE_SLOTS - 1, 1);
    let wanted = plain_stretch(&mut s, ordinary);
    let cold = plan(&s, RATE);
    assert_stretch(&cold, 1, wanted);
    let actual = compile_live(&s.project, &mut store, &registry, RATE).unwrap();
    assert_eq!(old.plan.buses()[0].clips.len(), CACHE_SLOTS - 1);
    drop(old);
    let released = compile_live(&s.project, &mut store, &registry, RATE).unwrap();
    assert_stretch(&released, 1, wanted);
    assert_eq!(
        released.plan.buses()[1].clips[0].pcm.samples,
        cold.plan.buses()[1].clips[0].pcm.samples
    );
    assert_stretch(&actual, 1, wanted);
    cache_refuses_only_last_take(&s, &actual, old_track, 0);
    assert!(
        released.diagnostics.is_empty(),
        "{:?}",
        released.diagnostics
    );
    assert_eq!(released.plan.buses()[0].clips.len(), 1);
    assert_eq!(
        released.plan.buses()[0].clips[0].pcm.samples,
        cold.plan.buses()[0].clips[0].pcm.samples
    );
    assert_eq!(
        actual.plan.buses()[1].clips[0].pcm.samples,
        cold.plan.buses()[1].clips[0].pcm.samples
    );
}
