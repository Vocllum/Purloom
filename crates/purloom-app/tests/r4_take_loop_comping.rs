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
