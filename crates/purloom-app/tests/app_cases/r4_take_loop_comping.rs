use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use purloom_app::studio::{CompSegment, CompingError, Services, Studio};
use purloom_core::{
    open_project, save_atomic, validate_project, AssetId, Command, Project, Tick, TrackId, PPQ,
};

const SAMPLE_RATE: u32 = 48_000;
const BAR_TICKS: i64 = PPQ * 4; // 3840 ticks = 2.0s @ 120 BPM = 96_000 frames @ 48 kHz
const BAR_FRAMES: i64 = 96_000;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-r4-comping-{label}-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn setup_audio_studio(folder: PathBuf, asset_frames: i64) -> (Studio, TrackId, AssetId) {
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder,
        Services::headless(),
    );

    let track_applied = studio.commit(Command::AddTrack {
        name: "Vocal".to_owned(),
    });
    assert!(track_applied.changed);
    let track_id = TrackId(track_applied.changes.created[0]);

    let asset_applied = studio.commit(Command::AddAsset {
        rel_path: "audio/vocal-loop.wav".to_owned(),
        content_hash: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        channels: 1,
        sample_rate: SAMPLE_RATE,
        frames: asset_frames,
    });
    assert!(asset_applied.changed);
    let asset_id = AssetId(asset_applied.changes.created[0]);

    (studio, track_id, asset_id)
}

fn assert_partition_invariants(segments: &[CompSegment]) {
    for pair in segments.windows(2) {
        assert!(
            pair[0].start < pair[0].end,
            "segment must be non-empty: {:?}",
            pair[0]
        );
        assert!(
            pair[1].start < pair[1].end,
            "segment must be non-empty: {:?}",
            pair[1]
        );
        assert!(
            pair[0].end <= pair[1].start,
            "comp segments must be monotonic and overlap-free: {:?} vs {:?}",
            pair[0],
            pair[1]
        );
    }
    if let Some(first) = segments.first() {
        assert!(first.start < first.end);
    }
}

#[test]
fn three_pass_loop_recording_splits_into_take_lanes_and_undoes_in_one_step() {
    let temp = TempDir::new("split-passes");
    let (mut studio, track_id, asset_id) = setup_audio_studio(temp.0.clone(), BAR_FRAMES * 3);

    let before_snapshot = studio.project().snapshot();
    let loop_start = Tick(BAR_TICKS); // Bar 2
    let loop_end = Tick(BAR_TICKS * 2); // Bar 3
    let total_ticks = BAR_TICKS * 3;

    let report = studio
        .split_recording_into_take_lanes(track_id, asset_id, loop_start, loop_end, total_ticks)
        .expect("3-pass loop split should succeed");

    assert_eq!(report.passes.len(), 3);
    assert_eq!(studio.take_lanes(track_id).len(), 3);

    for (idx, pass) in report.passes.iter().enumerate() {
        assert_eq!(pass.lane_index, idx);
        assert_eq!(pass.name, format!("Take {}", idx + 1));
        assert_eq!(pass.start, loop_start);
        assert_eq!(pass.end, loop_end);
        assert_eq!(pass.source_offset_ticks, (idx as i64) * BAR_TICKS);
        assert_eq!(pass.source_offset_frames, (idx as i64) * BAR_FRAMES);
        assert_eq!(pass.source_frames, BAR_FRAMES);

        let clip = studio
            .project()
            .clips()
            .get(&pass.clip_id)
            .expect("backing take clip must exist");
        assert_eq!(clip.track, track_id);
        assert_eq!(clip.asset, asset_id);
        assert_eq!(clip.start, loop_start);
        assert_eq!(clip.source_offset, (idx as i64) * BAR_FRAMES);
        assert_eq!(clip.source_frames, BAR_FRAMES);
        assert_eq!(studio.project().clip_end(pass.clip_id), Some(loop_end));
    }

    // Latest pass owns the initial non-overlapping comp range.
    assert_eq!(report.active_segments.len(), 1);
    assert_eq!(report.active_segments[0].lane_index, 2);
    assert_eq!(report.active_segments[0].start, loop_start);
    assert_eq!(report.active_segments[0].end, loop_end);
    assert_partition_invariants(&report.active_segments);
    validate_project(studio.project()).expect("project with take lanes must validate");

    // Reject an asset that is too short for the requested passes without mutating state.
    let err = studio
        .split_recording_into_take_lanes(track_id, asset_id, loop_start, loop_end, BAR_TICKS * 4)
        .expect_err("oversized total_ticks should be rejected");
    assert!(matches!(err, CompingError::AssetTooShort { .. }));

    // Single undo removes all 3 take lanes and their backing clips atomically.
    let undo_applied = studio.undo();
    assert!(undo_applied.changed);
    assert!(studio.take_lanes(track_id).is_empty());
    assert_eq!(studio.project().clips().len(), 0);
    assert_eq!(studio.project().tracks(), before_snapshot.tracks());
    validate_project(studio.project()).expect("post-undo project must validate");
}

#[test]
fn overlapping_comp_swipes_maintain_half_open_partition_and_audition_preserves_comp() {
    let temp = TempDir::new("swipe-audition");
    let (mut studio, track_id, asset_id) = setup_audio_studio(temp.0.clone(), BAR_FRAMES * 3);

    let loop_start = Tick(0);
    let loop_end = Tick(BAR_TICKS);
    let split = studio
        .split_recording_into_take_lanes(track_id, asset_id, loop_start, loop_end, BAR_TICKS * 3)
        .expect("3-pass loop split should succeed");

    // Swipe 1: lane 1 takes [960, 2880), splitting lane 2 into [0, 960) and [2880, 3840).
    let swipe_1 = studio
        .swipe_comp_range(track_id, 1, Tick(PPQ), Tick(PPQ * 3))
        .expect("first swipe should succeed");
    assert!(swipe_1.changed);
    assert_partition_invariants(&swipe_1.segments);
    assert_eq!(
        swipe_1
            .segments
            .iter()
            .map(|s| (s.lane_index, s.start, s.end))
            .collect::<Vec<_>>(),
        vec![
            (2, Tick(0), Tick(PPQ)),
            (1, Tick(PPQ), Tick(PPQ * 3)),
            (2, Tick(PPQ * 3), Tick(PPQ * 4)),
        ]
    );

    // Swipe 2: lane 0 takes [1920, 3360), trimming lane 1's right tail and lane 2's left head.
    let swipe_2 = studio
        .swipe_comp_range(track_id, 0, Tick(PPQ * 2), Tick(PPQ * 3 + PPQ / 2))
        .expect("second overlapping swipe should succeed");
    assert!(swipe_2.changed);
    assert_partition_invariants(&swipe_2.segments);
    let expected_after_swipe_2 = vec![
        (2, Tick(0), Tick(PPQ)),
        (1, Tick(PPQ), Tick(PPQ * 2)),
        (0, Tick(PPQ * 2), Tick(PPQ * 3 + PPQ / 2)),
        (2, Tick(PPQ * 3 + PPQ / 2), Tick(PPQ * 4)),
    ];
    assert_eq!(
        swipe_2
            .segments
            .iter()
            .map(|s| (s.lane_index, s.start, s.end))
            .collect::<Vec<_>>(),
        expected_after_swipe_2
    );

    // Solo take-lane auditioning must not mutate project state, revision, or comp ranges.
    let rev_before_audition = studio.revision();
    let edits_before_audition = studio.edits();
    assert_eq!(studio.audition_take_lane(track_id), None);

    studio.set_audition_take_lane(track_id, Some(0));
    assert_eq!(studio.audition_take_lane(track_id), Some(0));
    assert_eq!(studio.revision(), rev_before_audition);
    assert_eq!(studio.edits(), edits_before_audition);

    let effective_solo = studio.effective_comp_segments(track_id);
    assert_eq!(effective_solo.len(), 1);
    assert_eq!(effective_solo[0].lane_index, 0);
    assert_eq!(effective_solo[0].clip_id, split.passes[0].clip_id);
    assert_eq!(effective_solo[0].start, loop_start);
    assert_eq!(effective_solo[0].end, loop_end);

    // Underlying active comp partition remains completely intact.
    assert_eq!(
        studio
            .active_comp_segments(track_id)
            .iter()
            .map(|s| (s.lane_index, s.start, s.end))
            .collect::<Vec<_>>(),
        expected_after_swipe_2
    );

    // Clearing audition restores normal comp playback view.
    studio.set_audition_take_lane(track_id, None);
    assert_eq!(studio.audition_take_lane(track_id), None);
    assert_eq!(
        studio.effective_comp_segments(track_id),
        studio.active_comp_segments(track_id)
    );

    // Single undo reverts swipe 2 atomically back to swipe 1's partition.
    assert!(studio.undo().changed);
    let after_undo = studio.active_comp_segments(track_id);
    assert_partition_invariants(&after_undo);
    assert_eq!(
        after_undo
            .iter()
            .map(|s| (s.lane_index, s.start, s.end))
            .collect::<Vec<_>>(),
        vec![
            (2, Tick(0), Tick(PPQ)),
            (1, Tick(PPQ), Tick(PPQ * 3)),
            (2, Tick(PPQ * 3), Tick(PPQ * 4)),
        ]
    );
    validate_project(studio.project()).expect("comping state must validate after undo");
}

#[test]
fn flatten_comp_to_clips_materializes_crossfaded_clips_roundtrips_and_undoes_atomically() {
    let temp = TempDir::new("flatten-roundtrip");
    let (mut studio, track_id, asset_id) = setup_audio_studio(temp.0.clone(), BAR_FRAMES * 3);

    // Place an unrelated arrangement clip later on the same track to confirm flatten preserves it.
    let unrelated = studio.commit(Command::AddClip {
        track: track_id,
        asset: asset_id,
        start: Tick(BAR_TICKS * 4),
        source_offset: 0,
        source_frames: BAR_FRAMES / 4,
    });
    assert!(unrelated.changed);
    let unrelated_clip_id = purloom_core::ClipId(unrelated.changes.created[0]);

    let loop_start = Tick(0);
    let loop_end = Tick(BAR_TICKS);
    studio
        .split_recording_into_take_lanes(track_id, asset_id, loop_start, loop_end, BAR_TICKS * 3)
        .expect("3-pass loop split should succeed");

    // Build a 3-segment contiguous comp across all 3 passes:
    // [0, 960) -> Take 1 (lane 0), [960, 2880) -> Take 2 (lane 1), [2880, 3840) -> Take 3 (lane 2).
    studio
        .swipe_comp_range(track_id, 0, Tick(0), Tick(PPQ))
        .expect("swipe lane 0");
    studio
        .swipe_comp_range(track_id, 1, Tick(PPQ), Tick(PPQ * 3))
        .expect("swipe lane 1");

    // Capture full multi-lane comping state before flatten.
    let pre_flatten_lanes = studio.take_lanes(track_id);
    let pre_flatten_segments = studio.active_comp_segments(track_id);
    let pre_flatten_clip_ids: Vec<_> = studio.project().clips().keys().copied().collect();
    assert_eq!(pre_flatten_lanes.len(), 3);
    assert_eq!(pre_flatten_segments.len(), 3);

    // Enable solo audition before flatten to confirm flatten clears transient audition state.
    studio.set_audition_take_lane(track_id, Some(1));
    assert_eq!(studio.audition_take_lane(track_id), Some(1));

    let crossfade_ticks = 48;
    let report = studio
        .flatten_comp_to_clips(track_id, crossfade_ticks)
        .expect("flatten_comp_to_clips should succeed");

    assert_eq!(report.removed_lanes.len(), 3);
    assert_eq!(report.removed_take_clips.len(), 3);
    assert_eq!(report.clips.len(), 3);
    assert!(studio.take_lanes(track_id).is_empty());
    assert_eq!(studio.audition_take_lane(track_id), None);
    assert!(
        studio.project().clips().contains_key(&unrelated_clip_id),
        "unrelated track clip must be preserved"
    );

    // Verify true half-crossfade seam overlap, frame-accurate source offsets, and internal seam fades.
    let beat_frames = BAR_FRAMES / 4; // 24_000 frames per beat
    let half_fade_ticks = crossfade_ticks / 2; // 24 ticks
    let half_fade_frames = half_fade_ticks * (BAR_FRAMES / BAR_TICKS); // 600 frames
    let expected = [
        (
            0,
            Tick(0),
            Tick(PPQ + half_fade_ticks),
            0,
            beat_frames + half_fade_frames,
            Tick(0),
            Tick(crossfade_ticks),
        ),
        (
            1,
            Tick(PPQ - half_fade_ticks),
            Tick(PPQ * 3 + half_fade_ticks),
            BAR_FRAMES + beat_frames - half_fade_frames,
            beat_frames * 2 + half_fade_frames * 2,
            Tick(crossfade_ticks),
            Tick(crossfade_ticks),
        ),
        (
            2,
            Tick(PPQ * 3 - half_fade_ticks),
            Tick(PPQ * 4),
            BAR_FRAMES * 2 + beat_frames * 3 - half_fade_frames,
            beat_frames + half_fade_frames,
            Tick(crossfade_ticks),
            Tick(0),
        ),
    ];

    for (flat, (lane_idx, start, end, offset, frames, fade_in, fade_out)) in
        report.clips.iter().zip(expected)
    {
        assert_eq!(flat.source_lane_index, lane_idx);
        assert_eq!(flat.start, start);
        assert_eq!(flat.end, end);
        assert_eq!(flat.source_offset, offset);
        assert_eq!(flat.source_frames, frames);
        assert_eq!(flat.fade_in_ticks, fade_in);
        assert_eq!(flat.fade_out_ticks, fade_out);

        let clip = studio
            .project()
            .clips()
            .get(&flat.clip_id)
            .expect("flattened clip must exist in project");
        assert_eq!(clip.start, start);
        assert_eq!(clip.source_offset, offset);
        assert_eq!(clip.source_frames, frames);
        assert_eq!(studio.project().clip_end(flat.clip_id), Some(end));

        let mix = studio
            .project()
            .clip_mix_props(flat.clip_id)
            .expect("flattened clip at seam must carry ClipMixProps");
        assert_eq!(mix.fade_in_ticks, fade_in);
        assert_eq!(mix.fade_out_ticks, fade_out);
    }

    validate_project(studio.project()).expect("flattened project must validate");

    // Save to .purloom and reload to verify persistence of flattened clips and seam fades.
    let project_file = temp.0.join("comped.purloom");
    save_atomic(studio.project(), &project_file).expect("save_atomic must succeed");
    let reloaded = open_project(&project_file).expect("open_project must reload cleanly");
    validate_project(&reloaded.project).expect("reloaded project must validate");
    assert_eq!(&reloaded.project, studio.project());
    assert!(reloaded.project.take_lanes().is_empty());
    for flat in &report.clips {
        let mix = reloaded
            .project
            .clip_mix_props(flat.clip_id)
            .expect("seam fades must survive .purloom reload");
        assert_eq!(mix.fade_in_ticks, flat.fade_in_ticks);
        assert_eq!(mix.fade_out_ticks, flat.fade_out_ticks);
    }

    // SINGLE studio.undo() must restore the full multi-lane comping state and remove flattened clips.
    assert!(studio.undo().changed);
    validate_project(studio.project()).expect("project after flatten undo must validate");
    assert_eq!(studio.take_lanes(track_id), pre_flatten_lanes);
    assert_eq!(studio.active_comp_segments(track_id), pre_flatten_segments);
    let restored_clip_ids: Vec<_> = studio.project().clips().keys().copied().collect();
    assert_eq!(restored_clip_ids, pre_flatten_clip_ids);
    for flat in &report.clips {
        assert!(!studio.project().clips().contains_key(&flat.clip_id));
        assert!(studio.project().clip_mix_props(flat.clip_id).is_none());
    }

    // Redo re-applies flatten cleanly.
    assert!(studio.redo().changed);
    assert!(studio.take_lanes(track_id).is_empty());
    for flat in &report.clips {
        assert!(studio.project().clips().contains_key(&flat.clip_id));
    }
    validate_project(studio.project()).expect("project after flatten redo must validate");
}

fn recorded_comp(folder: &std::path::Path) -> (Studio, TrackId, AssetId) {
    use purloom_audio_io::{encode_wav, import_wav_into, Dither, OutputFormat};
    let mut studio = Studio::from_project(
        Project::new(),
        BTreeMap::new(),
        folder.to_path_buf(),
        Services::headless(),
    );
    let added = studio.commit(Command::AddTrack {
        name: "Three passes".into(),
    });
    let track = TrackId(added.changes.created[0]);
    let samples: Vec<f32> = [0.125, 0.375, -0.25]
        .into_iter()
        .flat_map(|v| std::iter::repeat_n(v, BAR_FRAMES as usize))
        .collect();
    let path = folder.join("three-passes.wav");
    fs::write(
        &path,
        encode_wav(
            &samples,
            1,
            SAMPLE_RATE,
            OutputFormat::Float32,
            Dither::None,
        )
        .unwrap(),
    )
    .unwrap();
    let import = import_wav_into(folder, &path, studio.project()).unwrap();
    let asset = AssetId(studio.commit(import.add_asset()).changes.created[0]);
    let split = studio
        .split_recording_into_take_lanes(track, asset, Tick(0), Tick(BAR_TICKS), BAR_TICKS * 3)
        .unwrap();
    assert_eq!(split.passes.len(), 3);
    assert_eq!(split.active_segments.len(), 1);
    assert_eq!(split.active_segments[0].lane_index, 2);
    for beat in [1, 3] {
        assert!(
            studio
                .swipe_comp_range(track, 0, Tick(beat * PPQ), Tick((beat + 1) * PPQ))
                .unwrap()
                .changed
        );
    }
    assert_eq!(
        studio
            .active_comp_segments(track)
            .iter()
            .map(|s| s.lane_index)
            .collect::<Vec<_>>(),
        [2, 0, 2, 0]
    );
    (studio, track, asset)
}

fn comp_signal(studio: &Studio) -> Vec<f32> {
    use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
    use purloom_devices::ModuleRegistry;
    use purloom_engine::{
        compile_with_project_fades, prepare_assets, render_offline, EngineConfig,
    };

    let mut store = AssetStore::new(studio.folder().unwrap().to_path_buf(), DEFAULT_BUDGET_BYTES);
    let project = studio.project();
    prepare_assets(project, &mut store, SAMPLE_RATE).unwrap();
    let built =
        compile_with_project_fades(project, &store, &ModuleRegistry::builtin(), SAMPLE_RATE)
            .unwrap();
    assert!(purloom_engine::audible_errors(project, &built.diagnostics).is_empty());
    render_offline(
        EngineConfig::new(SAMPLE_RATE),
        built.plan,
        BAR_FRAMES as usize,
    )
    .unwrap()
}

#[test]
fn mute_audio_clip_freeze_tracks_only_audible_comp_edges_but_restores_every_pass() {
    use purloom_app::studio::FreezeOptions;

    for (index, begin, end) in [(0, 0, 3), (2, 1, 4)] {
        let temp = TempDir::new("muted-swipes");
        let (mut studio, track, _) = recorded_comp(&temp.0);
        let active = studio.active_comp_segments(track);
        let source = active
            .iter()
            .find(|s| s.lane_index == index)
            .unwrap()
            .clip_id;
        assert!(
            studio
                .set_clip_mix_props(
                    source,
                    Some(purloom_core::ClipMixProps {
                        muted: true,
                        ..Default::default()
                    })
                )
                .changed
        );
        let original = comp_signal(&studio);
        let report = studio
            .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
            .unwrap();
        assert_eq!(report.start_tick, Tick(PPQ * begin));
        assert_eq!(report.content_end_tick, Tick(PPQ * end));
        assert_eq!(report.frames, 3 * i64::from(report.sample_rate) / 2);
        let sample = comp_signal(&studio);
        for beat in 0..4 {
            let at = (2 * beat + 1) * BAR_FRAMES as usize / 8;
            assert!((sample[2 * at] - original[2 * at]).abs() < 1e-5);
        }
        let thaw = studio.unfreeze_track(track).unwrap();
        assert_eq!(thaw.restored_audio_clips.len(), 3);
        assert_eq!(studio.active_comp_segments(track).len(), 4);
        assert!(comp_signal(&studio) == original);
    }
}

#[test]
fn frozen_comp_round_trip_restores_every_pass_and_swipe_with_new_clip_ids() {
    use purloom_app::studio::FreezeOptions;

    let temp = TempDir::new("frozen-swipes");
    let (mut studio, track, _) = recorded_comp(&temp.0);
    let original = studio.project().snapshot();
    let reference = comp_signal(&studio);
    for (beat, level) in [-0.25, 0.125, -0.25, 0.125].into_iter().enumerate() {
        let middle = (2 * beat + 1) * BAR_FRAMES as usize / 8;
        assert!(
            (reference[2 * middle] - level).abs() < 1e-5,
            "beat {beat}, heard {}",
            reference[2 * middle]
        );
    }

    let report = studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let frozen = studio.project().snapshot();
    save_atomic(&frozen, &temp.0.join("project.purloom")).unwrap();
    let mut reopened = Studio::open_folder(&temp.0, Services::headless()).unwrap();
    assert!(reopened.is_track_frozen(track));
    let thaw = reopened.unfreeze_track(track).unwrap();
    assert_eq!(thaw.removed_clip_id, Some(report.clip_id));
    assert_eq!(thaw.restored_audio_clips.len(), 3);
    let check = |app: &Studio| {
        let restored = app.project();
        validate_project(restored).unwrap();
        assert!(!app.is_track_frozen(track));
        assert_eq!(restored.clips_on_track(track).count(), 3);
        assert_eq!(restored.take_lanes().len(), 3);
        let mut remap = BTreeMap::new();
        for (id, before) in original.take_lanes() {
            let after = &restored.take_lanes()[id];
            assert_eq!(after.name, before.name);
            let old = before.source_clip.unwrap();
            let new = after.source_clip.expect("take lost its backing clip");
            assert!(thaw.restored_audio_clips.contains(&new));
            assert_ne!(old, new);
            let mut expected = original.clips()[&old];
            expected.id = new;
            assert_eq!(restored.clips()[&new], expected);
            remap.insert(old, new);
        }
        for (id, lane) in original.take_lanes() {
            let ranges: Vec<_> = lane
                .active_ranges
                .iter()
                .map(|&(lo, hi, clip)| (lo, hi, remap[&clip]))
                .collect();
            assert_eq!(restored.take_lanes()[id].active_ranges, ranges);
        }
        let actual = comp_signal(app);
        assert_eq!(actual.len(), reference.len());
        let error = actual
            .iter()
            .zip(&reference)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(error < 1e-6, "inactive take leaked: max error={error}");
    };
    check(&reopened);
    assert!(reopened.undo().changed);
    assert!(reopened.is_track_frozen(track));
    assert_eq!(reopened.project().take_lanes(), frozen.take_lanes());
    assert_eq!(reopened.project().clips(), frozen.clips());
    assert!(reopened.redo().changed);
    check(&reopened);
}

fn conflicting_comp_edit(edit: impl FnOnce(&mut Studio, TrackId, AssetId, purloom_core::LaneId)) {
    use purloom_app::studio::FreezeOptions;

    let temp = TempDir::new("frozen-edit");
    let (mut studio, track, asset) = recorded_comp(&temp.0);
    let lane = studio.take_lanes(track)[0].id;
    let report = studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let wav = temp.0.join(report.rel_path);
    let pcm = fs::read(&wav).unwrap();
    edit(&mut studio, track, asset, lane);
    let before = studio.project().snapshot();
    let revision = studio.revision();
    let undo = studio.history().undo_len();
    let redo = studio.history().redo_len();
    let result = studio.unfreeze_track(track);
    assert!(result.is_err(), "overwrote a newer comp: {result:?}");
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.revision(), revision);
    assert_eq!(studio.history().undo_len(), undo);
    assert_eq!(studio.history().redo_len(), redo);
    assert!(studio.is_track_frozen(track));
    assert!(fs::read(wav).unwrap() == pcm);
}

#[test]
fn frozen_comp_rejects_unfreeze_after_a_lane_was_deleted() {
    conflicting_comp_edit(|studio, _, _, id| {
        assert!(studio.commit(Command::RemoveTakeLane { id }).changed)
    });
}

#[test]
fn frozen_comp_rejects_unfreeze_after_a_lane_was_reassigned() {
    conflicting_comp_edit(|studio, track, asset, id| {
        let fresh = studio
            .create_audio_clip(track, asset, Tick(0), BAR_FRAMES, BAR_FRAMES)
            .unwrap();
        assert!(
            studio
                .commit(Command::SetTakeLaneSourceClip {
                    id,
                    source_clip: Some(fresh)
                })
                .changed
        );
    });
}

#[test]
fn frozen_comp_rejects_unfreeze_after_a_new_swipe_without_a_source_change() {
    conflicting_comp_edit(|studio, track, asset, id| {
        let fresh = studio
            .create_audio_clip(track, asset, Tick(0), BAR_FRAMES, BAR_FRAMES)
            .unwrap();
        assert!(
            studio
                .commit(Command::SetCompRegion {
                    take_lane: id,
                    active_ranges: vec![(Tick(0), Tick(PPQ), fresh)]
                })
                .changed
        );
    });
}

fn assert_comp_guard(studio: &Studio, before: &Project, undo: usize, message: &str) {
    let middle_of_third_beat = 5 * BAR_FRAMES as usize / 8;
    let heard = comp_signal(studio)[2 * middle_of_third_beat];
    assert!(
        (heard + 0.25).abs() < 1e-5,
        "unselected third beat: {heard}"
    );
    assert_eq!(studio.project(), before);
    assert_eq!(studio.history().undo_len(), undo);
    assert!(
        message.contains("新轨")
            || message.contains("新音轨")
            || message.contains("压实")
            || message.contains("合成"),
        "no recovery path for the active comp: {message}"
    );
}

#[test]
fn take_print_replacing_the_second_beat_cannot_release_the_other_passes() {
    use purloom_app::studio::{BounceTarget, FreezeOptions};
    let temp = TempDir::new("replace-comp-range");
    let (mut studio, track, _) = recorded_comp(&temp.0);
    let before = studio.project().snapshot();
    let undo = studio.history().undo_len();
    let result = studio.bounce_range_in_place(
        track,
        Tick(PPQ),
        Tick(2 * PPQ),
        BounceTarget::ReplaceOnTrack,
        FreezeOptions::default().with_tail_seconds(0.0),
    );
    let message = result.err().map(|e| e.to_string()).unwrap_or_default();
    assert_comp_guard(&studio, &before, undo, &message);
}

#[test]
fn take_print_v2_range_consolidation_never_detaches_overlapping_passes() {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};
    let temp = TempDir::new("v2-comp-range");
    let (studio, track, _) = recorded_comp(&temp.0);
    save_atomic(studio.project(), &temp.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    let before = app.studio().project().snapshot();
    let undo = app.studio().history().undo_len();
    let wb = app.workbench_mut();
    wb.vm.view_mode = ViewMode::Arrange;
    wb.arranger_range = Some((track.0, PPQ as f64, (PPQ * 2) as f64));
    assert_eq!(wb.arranger_range_clip_ids().unwrap().len(), 3);
    app.dispatch_actions(&[V2Action::ConsolidateSelectedClips]);
    assert_comp_guard(
        app.studio(),
        &before,
        undo,
        app.last_error().unwrap_or_default(),
    );
}

#[test]
fn take_print_cannot_destroy_an_inactive_source_but_an_ordinary_clip_still_consolidates() {
    let temp = TempDir::new("inactive-comp-pass");
    let (mut studio, track, asset) = recorded_comp(&temp.0);
    let ordinary = studio
        .create_audio_clip(track, asset, Tick(BAR_TICKS), 0, BAR_FRAMES)
        .unwrap();
    let before = studio.project().snapshot();
    let idle = before
        .take_lanes()
        .values()
        .find(|lane| lane.active_ranges.is_empty())
        .unwrap()
        .source_clip
        .unwrap();
    let undo = studio.history().undo_len();
    let edit = studio.consolidate_clips(&[idle], None);
    assert!(!edit.changed, "inactive take was replaced by silence");
    assert_comp_guard(
        &studio,
        &before,
        undo,
        edit.message.as_deref().unwrap_or_default(),
    );
    let edit = studio.consolidate_clips(&[ordinary], None);
    assert!(edit.changed, "{edit:?}");
    assert_eq!(studio.project().take_lanes(), before.take_lanes());
    assert!(studio.project().audio_clip(ordinary).is_none());
}

#[test]
fn take_print_second_beat_to_a_new_track_uses_the_swiped_pass() {
    use purloom_app::studio::{BounceTarget, FreezeOptions};
    let temp = TempDir::new("new-comp-print");
    let (mut studio, track, _) = recorded_comp(&temp.0);
    let before = studio.project().snapshot();
    let report = studio
        .bounce_range_in_place(
            track,
            Tick(PPQ),
            Tick(2 * PPQ),
            BounceTarget::NewAudioTrack { name: None },
            FreezeOptions::default().with_tail_seconds(0.0),
        )
        .unwrap();
    assert_ne!(report.target_track_id, track);
    assert_eq!(report.replaced_clips, 0);
    let (spec, pcm) = crate::e2e_r2_support::read_wav_f32(&temp.0.join(report.rel_path));
    assert_eq!(spec.channels, 2);
    assert_eq!(pcm.len(), BAR_FRAMES as usize / 4 * 2);
    let middle = &pcm[pcm.len() / 4..3 * pcm.len() / 4];
    assert!(middle.iter().all(|v| (v - 0.125).abs() < 1e-5));
    assert_eq!(studio.project().take_lanes(), before.take_lanes());
    assert!(studio.undo().changed);
    assert_eq!(studio.project().clips(), before.clips());
}

fn check_frozen_assignment(replace: bool) {
    use purloom_app::studio::FreezeOptions;
    let dir = TempDir::new("frozen-kit-slot");
    let mut studio = Studio::create_starter(dir.0.clone(), Services::headless()).unwrap();
    let drums = studio
        .project()
        .tracks()
        .iter()
        .find(|t| t.name == "Drums")
        .unwrap();
    let track = drums.id;
    let pads = &drums.devices[0].inner.as_ref().unwrap().nodes;
    let sampler = |index: usize| {
        pads[index]
            .inner
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|d| {
                d.assets
                    .iter()
                    .next()
                    .map(|(k, &asset)| (d.id, k.clone(), asset))
            })
            .unwrap()
    };
    let (_, _, kick) = sampler(0);
    let (id, slot, snare) = sampler(1);
    assert_ne!(kick, snare);
    let original = comp_signal(&studio);
    let print = studio
        .freeze_track(track, FreezeOptions::default().with_tail_seconds(0.0))
        .unwrap();
    let bind = |asset| Command::SetDeviceAsset {
        id,
        slot: slot.clone(),
        asset,
    };
    let altered = replace.then_some(kick);
    assert!(studio.commit(bind(altered)).changed);
    save_atomic(studio.project(), &dir.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut studio = Studio::open_folder(&dir.0, Services::headless()).unwrap();
    let before = studio.project().snapshot();
    assert_eq!(
        before.device(id).unwrap().assets.get(&slot).copied(),
        altered
    );
    let revision = studio.revision();
    let bytes = fs::read(dir.0.join(&print.rel_path)).unwrap();
    let result = studio.unfreeze_track(track);
    assert!(
        result.is_err(),
        "Snare reassigned to {altered:?}: {result:?}"
    );
    assert_eq!(studio.project(), &before);
    assert_eq!(studio.revision(), revision);
    assert_eq!(
        (studio.history().undo_len(), studio.history().redo_len()),
        (0, 0)
    );
    assert!(studio.is_track_frozen(track));
    assert!(fs::read(dir.0.join(&print.rel_path)).unwrap() == bytes);

    assert!(studio.commit(bind(Some(snare))).changed);
    assert_eq!(
        studio.unfreeze_track(track).unwrap().removed_clip_id,
        Some(print.clip_id)
    );
    assert_eq!(
        studio.project().device(id).unwrap().assets.get(&slot),
        Some(&snare)
    );
    let restored = comp_signal(&studio);
    assert_eq!(original.len(), restored.len());
    assert!(original
        .iter()
        .zip(&restored)
        .all(|(a, b)| (a - b).abs() < 1e-5));
}

#[test]
fn frozen_assignment_unbound_snare_preserves_the_print_on_reopen() {
    check_frozen_assignment(false);
}

#[test]
fn frozen_assignment_valid_kick_cannot_stand_in_for_the_original_snare() {
    check_frozen_assignment(true);
}

fn edit_second_beat_of_swiped_takes(action: purloom_features::V2Action) {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};

    let temp = TempDir::new("take-edit");
    let (studio, track, _) = recorded_comp(&temp.0);
    save_atomic(studio.project(), &temp.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    let before = app.studio().project().snapshot();
    let revision = app.studio().revision();
    let undo = app.studio().history().undo_len();
    let redo = app.studio().history().redo_len();
    app.workbench_mut().vm.view_mode = ViewMode::Arrange;
    if matches!(action, V2Action::SplitSelectedAt(_)) {
        let idle = before
            .take_lanes()
            .values()
            .find(|lane| lane.active_ranges.is_empty())
            .unwrap()
            .source_clip
            .unwrap();
        app.dispatch_actions(&[V2Action::SelectClip(idle.0)]);
        assert_eq!(app.workbench_mut().vm.selected_clip_id, idle.0);
    } else {
        let wb = app.workbench_mut();
        wb.arranger_range = Some((track.0, PPQ as f64, (PPQ * 2) as f64));
        assert_eq!(wb.arranger_range_clip_ids().unwrap().len(), 3);
    }
    app.dispatch_actions(&[action]);
    assert_comp_guard(
        app.studio(),
        &before,
        undo,
        app.last_error().unwrap_or_default(),
    );
    assert_eq!(app.studio().revision(), revision);
    assert_eq!(app.studio().history().redo_len(), redo);
}

#[test]
fn take_edit_v2_range_split_does_not_release_all_three_tails() {
    edit_second_beat_of_swiped_takes(purloom_features::V2Action::SplitSelectedClip);
}

#[test]
fn take_edit_v2_range_delete_does_not_release_all_three_tails() {
    edit_second_beat_of_swiped_takes(purloom_features::V2Action::DeleteSelectedClip);
}

#[test]
fn take_edit_v2_slice_cannot_make_the_inactive_pass_audible() {
    edit_second_beat_of_swiped_takes(purloom_features::V2Action::SplitSelectedAt(PPQ));
}

#[test]
fn take_edit_v2_allows_ordinary_slices_and_explicit_whole_clip_removal() {
    use purloom_app::V2HeadlessApp;
    use purloom_features::{V2Action, ViewMode};

    let temp = TempDir::new("take-edit-control");
    let (mut studio, track, asset) = recorded_comp(&temp.0);
    let ordinary = studio
        .create_audio_clip(track, asset, Tick(BAR_TICKS), 0, BAR_FRAMES)
        .unwrap();
    save_atomic(studio.project(), &temp.0.join("project.purloom")).unwrap();
    drop(studio);
    let mut app = V2HeadlessApp::open_folder(&temp.0, Services::headless()).unwrap();
    app.workbench_mut().vm.view_mode = ViewMode::Arrange;
    let before = app.studio().project().snapshot();
    let idle = before
        .take_lanes()
        .values()
        .find(|lane| lane.active_ranges.is_empty())
        .unwrap()
        .source_clip
        .unwrap();
    app.dispatch_actions(&[
        V2Action::SelectClip(ordinary.0),
        V2Action::SplitSelectedAt(BAR_TICKS + PPQ),
    ]);
    assert_eq!(
        app.studio().project().clips().len(),
        before.clips().len() + 1
    );
    assert_eq!(app.studio().project().take_lanes(), before.take_lanes());
    app.dispatch_actions(&[V2Action::SelectClip(idle.0), V2Action::DeleteSelectedClip]);
    assert!(app.studio().project().audio_clip(idle).is_none());
    app.dispatch_actions(&[V2Action::Undo]);
    assert_eq!(app.studio().project().take_lanes(), before.take_lanes());
    assert_eq!(
        app.studio().project().audio_clip(idle),
        before.audio_clip(idle)
    );
}

#[test]
fn take_edit_v2_range_duplicate_cannot_stack_every_pass_on_the_next_beat() {
    edit_second_beat_of_swiped_takes(purloom_features::V2Action::DuplicateSelectedClip);
}

#[path = "take_phase.rs"]
mod take_phase;
