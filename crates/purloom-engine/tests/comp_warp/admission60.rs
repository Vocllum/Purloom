use super::*;
use purloom_core::{Project, TrackId};
use purloom_engine::MAX_OVERLAP;

const RATE: u32 = 48_000;
const FRAMES_PER_TICK: i64 = 25;

fn crowd(s: &mut Studio, track: TrackId) {
    let room_tone = s.float("crowd-60.wav", &[0.015625; 1000], 1, RATE);
    for _ in 0..MAX_OVERLAP {
        s.clip(track, room_tone, 0, 0, 1000);
    }
}

fn warped(s: &mut Studio, track: TrackId, name: &str, pins: &[(u64, i64)]) -> ClipId {
    let raw: Vec<_> = (0..4096)
        .map(|i| ((i * 23 % 193) + 1) as f32 / 512.)
        .collect();
    let asset = s.float(name, &raw, 1, RATE);
    let clip = s.clip(track, asset, 0, 0, raw.len() as i64);
    s.run(Command::SetClipWarpSpec {
        clip,
        warp: Some(ClipWarpSpec {
            mode: WarpStretchMode::RePitch,
            pins: pins
                .iter()
                .map(|&(source_frame, tick)| WarpPin {
                    source_frame,
                    song_tick: Tick(tick),
                    locked: true,
                })
                .collect(),
        }),
    });
    clip
}

fn picks(s: &mut Studio, track: TrackId, ranges: Vec<(Tick, Tick, ClipId)>) -> LaneId {
    let take_lane = LaneId(s.project.next_id());
    s.run(Command::AddTakeLane {
        track,
        name: "Comp admission".to_owned(),
    });
    s.run(Command::SetCompRegion {
        take_lane,
        active_ranges: ranges,
    });
    take_lane
}

fn control(s: &Studio, project: &Project) -> Compiled {
    let c = compile_live(
        project,
        &mut s.store(BUDGET),
        &ModuleRegistry::builtin(),
        RATE,
    )
    .unwrap();
    assert!(c.diagnostics.is_empty(), "control: {:?}", c.diagnostics);
    c
}

fn only_dropped_overlap(c: &Compiled, clip: ClipId) {
    assert_eq!(c.diagnostics.len(), 1, "{:?}", c.diagnostics);
    assert_eq!(c.diagnostics[0].subject, Subject::Clip(clip));
    assert_eq!(c.diagnostics[0].kind, DiagnosticKind::OverlapDepthExceeded);
}

fn sound(c: Compiled, end_frame: usize, chunk: usize) -> Vec<f32> {
    let (mut engine, mut processor) = Engine::new(EngineConfig::new(RATE), c.plan).unwrap();
    engine.play().unwrap();
    let mut out = vec![f32::NAN; 2 * end_frame];
    for block in out.chunks_mut(2 * chunk) {
        assert_eq!(heap_events_during(|| processor.process(block)), 0);
    }
    assert!(out.iter().all(|v| v.is_finite()));
    out
}

#[test]
fn an_unplaceable_warp_pick_does_not_spend_the_pcm_of_another_track() {
    let mut s = Studio::new();
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = false;
    s.run(Command::SetProjectStudioFlags { flags });
    let first = s.track();
    crowd(&mut s, first);
    let length = 251_658;
    let blocked = warped(&mut s, first, "blocked-60.wav", &[(0, 0), (4096, length)]);
    picks(&mut s, first, vec![(Tick(0), Tick(length), blocked)]);
    let bytes = (length * FRAMES_PER_TICK * 8) as u64;
    assert!(bytes <= 48 << 20 && bytes + 8_000 > 48 << 20);

    let later = s.track();
    let audible = warped(
        &mut s,
        later,
        "audible-60.wav",
        &[(0, 0), (700, 35), (4096, 100)],
    );
    picks(&mut s, later, vec![(Tick(0), Tick(40), audible)]);
    let mut expected = s.project.snapshot();
    expected
        .set_clip_mix_props(
            blocked,
            Some(ClipMixProps {
                muted: true,
                ..Default::default()
            }),
        )
        .unwrap();
    let expected = control(&s, &expected);
    let wanted = &expected.plan.buses()[1].clips[0];
    assert_eq!(wanted.frames, 1000);
    assert!(wanted.pcm.samples.iter().any(|sample| sample.abs() > 0.05));

    let actual = plan(&s, RATE);
    only_dropped_overlap(&actual, blocked);
    assert_eq!(actual.plan.buses()[0].clips.len(), MAX_OVERLAP);
    let clips = &actual.plan.buses()[1].clips;
    assert_eq!(
        clips.len(),
        1,
        "a valid Warp on the second track went silent"
    );
    assert_eq!(
        (clips[0].start, clips[0].frames, clips[0].pcm_start),
        (0, 1000, 0)
    );
    assert_eq!(clips[0].pcm.samples, wanted.pcm.samples);
}

#[test]
fn rejecting_the_first_pick_does_not_drop_a_later_pick_or_its_crossfade() {
    let mut s = Studio::new();
    s.run(Command::SetEdgeFades(EdgeFades {
        length_us: 0,
        ..EdgeFades::LEGACY
    }));
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = true;
    flags.comp_settings.crossfade_ms = 10.0;
    flags.comp_settings.curve = 0.0;
    s.run(Command::SetProjectStudioFlags { flags });
    let track = s.track();
    crowd(&mut s, track);
    let source = warped(
        &mut s,
        track,
        "remaining-60.wav",
        &[(0, 0), (1400, 87), (4096, 192)],
    );
    let other = s.float("seam-60.wav", &[0.5; 4000], 1, RATE);
    let neighbor = s.clip(track, other, 45, 0, 4000);

    let kept = vec![
        (Tick(80), Tick(120), source),
        (Tick(120), Tick(160), neighbor),
    ];
    let mut full = vec![(Tick(0), Tick(20), source)];
    full.extend_from_slice(&kept);
    let lane = picks(&mut s, track, full);
    let mut expected = s.project.snapshot();
    expected
        .apply(Command::SetCompRegion {
            take_lane: lane,
            active_ranges: kept,
        })
        .unwrap();
    let expected = control(&s, &expected);
    let actual = plan(&s, RATE);
    only_dropped_overlap(&actual, source);

    let geometry = |c: &Compiled| {
        c.plan.buses()[0]
            .clips
            .iter()
            .skip(MAX_OVERLAP)
            .map(|c| (c.start, c.end(), c.fade_in, c.fade_out))
            .collect::<Vec<_>>()
    };
    let seam = vec![(2000, 3240, 0, 480), (2760, 4000, 480, 0)];
    assert_eq!(geometry(&expected), seam);
    assert_eq!(geometry(&actual), seam);

    let expected = sound(expected, 4050, 127);
    let actual = sound(actual, 4050, 37);
    assert!(expected[4140..6000].iter().any(|frame| frame.abs() > 0.05));
    assert!(expected[5520..6480].iter().any(|frame| frame.abs() > 0.05));
    assert!(actual
        .iter()
        .zip(expected.iter())
        .all(|(l, r)| l.to_bits() == r.to_bits()));
}

#[test]
fn a_short_pick_can_displace_a_long_run_without_blocking_the_next_warp() {
    let mut s = Studio::new();
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = false;
    s.run(Command::SetProjectStudioFlags { flags });
    let track = s.track();
    let bed = s.float("beds-60.wav", &[0.015625; 4000], 1, RATE);
    for _ in 0..MAX_OVERLAP - 1 {
        s.clip(track, bed, 0, 0, 4000);
    }
    let short = s.clip(track, bed, 0, 0, 800);
    let displaced = s.clip(track, bed, 4, 0, 4000);
    let later = warped(&mut s, track, "after-short-60.wav", &[(0, 0), (4096, 192)]);
    picks(
        &mut s,
        track,
        vec![(Tick(2), Tick(32), short), (Tick(40), Tick(64), later)],
    );

    let c = plan(&s, RATE);
    only_dropped_overlap(&c, displaced);
    let clips = &c.plan.buses()[0].clips;
    assert_eq!(clips.len(), MAX_OVERLAP + 1);
    let audible = clips.last().unwrap();
    assert_eq!(
        (audible.start, audible.frames, audible.pcm_start),
        (1000, 600, 1000)
    );
    assert!(audible.pcm.samples[2000..3200]
        .iter()
        .any(|sample| sample.abs() > 0.05));
}

#[test]
fn a_pick_beyond_the_offline_stop_must_not_report_a_hypothetical_overlap() {
    use purloom_engine::{compile_offline_mix_with_take_context, prepare_assets, OfflineTakeEnd};

    let mut s = Studio::new();
    let mut flags = s.project.studio_flags().clone();
    flags.comp_settings.auto_xfade = true;
    flags.comp_settings.crossfade_ms = 20.0;
    s.run(Command::SetProjectStudioFlags { flags });
    let track = s.track();
    crowd(&mut s, track);
    let outside = warped(&mut s, track, "after-print-60.wav", &[(0, 0), (4096, 192)]);
    picks(&mut s, track, vec![(Tick(24), Tick(40), outside)]);

    let project = &s.project;
    let mut store = s.store(BUDGET);
    prepare_assets(project, &mut store, RATE).unwrap();
    let (c, _guard) = compile_offline_mix_with_take_context(
        project,
        &store,
        &ModuleRegistry::builtin(),
        RATE,
        vec![],
        None,
        Some(OfflineTakeEnd {
            timing: project,
            frame: 500,
        }),
    )
    .unwrap();
    assert!(c.diagnostics.is_empty(), "{:?}", c.diagnostics);
    assert_eq!(c.plan.buses()[0].clips.len(), MAX_OVERLAP);
}
