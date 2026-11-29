#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/gen.rs"]
mod gen;
#[path = "common/naive.rs"]
mod naive;
#[path = "common/oracle.rs"]
mod oracle;

use frozen::Frozen;
use gen::{command_kind, fixture, random_command, SplitMix64, KINDS_THAT_CANNOT_FAIL, KIND_NAMES};
use naive::Model;
use oracle::Oracle;
use purloom_core::{
    required_reader, save_to_string, ClipId, Command, EdgeFadeMode, EdgeFades, Error, History,
    InvariantViolation, LoopRange, Project, Tick, TrackId,
};
use serde_json::Value;

fn move_clip(id: ClipId, track: TrackId, start: i64) -> Command {
    Command::MoveClip {
        id,
        track,
        start: Tick(start),
    }
}

fn with_next_id(serialized: &str, next_id: u64) -> String {
    let value: Value = serde_json::from_str(serialized).unwrap();
    let previous = value["next_id"].as_u64().unwrap();
    serialized.replacen(
        &format!("\"next_id\": {previous}"),
        &format!("\"next_id\": {next_id}"),
        1,
    )
}

fn range(start: i64, end: i64) -> Option<LoopRange> {
    Some(LoopRange {
        start: Tick(start),
        end: Tick(end),
    })
}

#[test]
fn edge_fades_are_one_history_step_and_invalid_lengths_leave_history_unchanged() {
    let mut project = Project::new();
    let mut history = History::new();
    let original = save_to_string(&project);
    let before = project.snapshot();
    let fades = EdgeFades {
        length_us: 50_000,
        mode: EdgeFadeMode::OnDemand,
    };
    let invalid = Command::SetEdgeFades(EdgeFades {
        length_us: 50_001,
        ..fades
    });
    let batch = Command::Batch(vec![Command::SetEdgeFades(fades), invalid]);
    assert!(matches!(
        history.do_(&mut project, batch),
        Err(Error::InvariantViolation(
            InvariantViolation::EdgeFadeLength
        ))
    ));
    assert_eq!(project, before);
    assert_eq!((history.undo_len(), history.is_dirty()), (0, false));

    history
        .do_(&mut project, Command::SetEdgeFades(fades))
        .unwrap();
    assert_eq!(project.edge_fades(), fades);
    assert_eq!(required_reader(&project), 7);
    assert_eq!((history.undo_len(), history.is_dirty()), (1, true));
    let changed = save_to_string(&project);

    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project, before);
    assert_eq!(save_to_string(&project), original);
    assert!(!history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.edge_fades(), fades);
    assert_eq!(save_to_string(&project), changed);
    assert!(history.is_dirty());
}

#[test]
fn loop_range_edits_undo_redo_and_move_the_saved_position() {
    let (mut project, _, _, _) = fixture(1);
    let mut history = History::new();
    assert!(history
        .do_(&mut project, Command::SetLoopRange(range(5, 5)))
        .is_err());
    assert_eq!((history.undo_len(), history.is_dirty()), (0, false));

    history
        .do_(&mut project, Command::SetLoopRange(range(10, 500)))
        .unwrap();
    assert_eq!(project.loop_range(), range(10, 500));
    assert!(history.is_dirty());
    history.mark_saved();
    history
        .do_(&mut project, Command::SetLoopRange(None))
        .unwrap();
    assert_eq!(project.loop_range(), None);
    assert!(history.is_dirty());
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.loop_range(), range(10, 500));
    assert!(!history.is_dirty());
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.loop_range(), None);
    assert!(history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.loop_range(), range(10, 500));
    assert!(!history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.loop_range(), None);
    assert!(history.is_dirty());

    history.begin_group().unwrap();
    for end in [100, 200, 300] {
        history
            .do_(&mut project, Command::SetLoopRange(range(0, end)))
            .unwrap();
    }
    history.end_group().unwrap();
    assert_eq!(project.loop_range(), range(0, 300));
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.loop_range(), None);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.loop_range(), range(0, 300));
}

#[test]
fn snapshots_of_random_projects_equal_the_original_and_never_share_state() {
    let (mut project, _, _, _) = fixture(2);
    let mut random = SplitMix64(0x5eed_5a9e_0c1d_2b3f);
    let mut with_range = 0;
    for round in 0..200 {
        let mut snapshot = project.snapshot();
        assert!(snapshot == project, "round {round}");
        assert_eq!(save_to_string(&snapshot), save_to_string(&project));
        with_range += usize::from(project.loop_range().is_some());
        let original = Frozen::of(&project);
        for _ in 0..5 {
            let _ = snapshot.apply(random_command(&snapshot, &mut random, 0));
        }
        original.assert_unchanged(&project);
        let edited = Frozen::of(&snapshot);
        for _ in 0..5 {
            let _ = project.apply(random_command(&project, &mut random, 0));
        }
        edited.assert_unchanged(&snapshot);
    }
    assert!(with_range > 0);
}

#[test]
fn history_restores_bytes_and_tracks_saved_positions_in_both_directions() {
    let (mut project, _, tracks, clips) = fixture(2);
    let initial = save_to_string(&project);
    let mut history = History::new();
    assert!(!history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    assert!(!history.redo(&mut project).unwrap());
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));

    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 111))
        .unwrap();
    let first = save_to_string(&project);
    assert!(history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), initial);
    assert!(!history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), first);
    history.mark_saved();
    assert!(!history.is_dirty());

    history
        .do_(
            &mut project,
            Command::TrimClip {
                id: clips[1],
                start: Tick(222),
                source_offset: 333,
                source_frames: 444,
            },
        )
        .unwrap();
    let second = save_to_string(&project);
    assert!(history.is_dirty());
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), first);
    assert!(!history.is_dirty());
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), initial);
    assert!(history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), first);
    assert!(!history.is_dirty());
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), second);
    assert!(history.is_dirty());
}

#[test]
fn a_new_branch_clears_redo_and_cannot_reach_its_discarded_save_point() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::default();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    history.mark_saved();
    history.undo(&mut project).unwrap();
    assert_eq!(history.redo_len(), 1);
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    assert!(history.is_dirty());
    assert_eq!(history.redo_len(), 0);
    assert!(!history.redo(&mut project).unwrap());
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.redo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.mark_saved();
    assert!(!history.is_dirty());
}

#[test]
fn empty_groups_preserve_redo_and_record_nothing() {
    let (mut project, _, tracks, clips) = fixture(1);
    let initial = save_to_string(&project);
    let mut history = History::new();
    history.begin_group().unwrap();
    assert_eq!(history.undo_len(), 0);
    history.end_group().unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
    assert!(!history.is_dirty());
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 25))
        .unwrap();
    let moved = save_to_string(&project);
    history.undo(&mut project).unwrap();
    history.begin_group().unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    history.end_group().unwrap();
    assert_eq!(save_to_string(&project), initial);
    assert!(!history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    history.redo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), moved);
}

#[test]
fn drag_group_restores_first_state_and_redoes_last_state_as_one_step() {
    let (mut project, _, tracks, clips) = fixture(3);
    let initial = save_to_string(&project);
    let mut history = History::new();
    history.begin_group().unwrap();
    for start in 1..=100 {
        history
            .do_(
                &mut project,
                move_clip(clips[0], tracks[start % 3], start as i64),
            )
            .unwrap();
        assert_eq!(history.undo_len(), 1);
        assert!(history.is_dirty());
    }
    history
        .do_(
            &mut project,
            Command::TrimClip {
                id: clips[0],
                start: Tick(200),
                source_offset: 300,
                source_frames: 400,
            },
        )
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 500))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[2], 600))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 700))
        .unwrap();
    let final_bytes = save_to_string(&project);
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 1);
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), initial);
    assert!(!history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(save_to_string(&project), final_bytes);
    assert_eq!(history.undo_len(), 1);
}

#[test]
fn save_points_inside_groups_track_the_current_position() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    history.mark_saved();
    assert!(!history.is_dirty());
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 20))
        .unwrap();
    assert!(history.is_dirty());
    history.end_group().unwrap();
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.redo(&mut project).unwrap();
    assert!(history.is_dirty());

    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 30))
        .unwrap();
    history.mark_saved();
    history.end_group().unwrap();
    assert!(!history.is_dirty());
    history.undo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.redo(&mut project).unwrap();
    assert!(!history.is_dirty());
}

#[test]
fn group_lifecycle_errors_leave_project_and_history_unchanged() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::new();
    assert!(matches!(history.end_group(), Err(Error::NoOpenGroup)));
    history.begin_group().unwrap();
    assert!(matches!(
        history.begin_group(),
        Err(Error::GroupAlreadyOpen)
    ));
    let before = Frozen::of(&project);
    assert!(matches!(history.undo(&mut project), Err(Error::GroupOpen)));
    assert!(matches!(history.redo(&mut project), Err(Error::GroupOpen)));
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
    assert!(!history.is_dirty());
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    let before = Frozen::of(&project);
    assert!(matches!(history.undo(&mut project), Err(Error::GroupOpen)));
    assert!(matches!(history.redo(&mut project), Err(Error::GroupOpen)));
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(history.is_dirty());
    history.end_group().unwrap();
    history.undo(&mut project).unwrap();
    assert!(!history.is_dirty());
}

#[test]
fn cancelling_a_group_undoes_it_and_leaves_undo_redo_and_the_save_point_as_begun() {
    let (mut project, _, tracks, clips) = fixture(2);
    let mut history = History::new();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 25))
        .unwrap();
    history.mark_saved();
    history
        .do_(&mut project, move_clip(clips[1], tracks[1], 35))
        .unwrap();
    history.undo(&mut project).unwrap();
    let begun = save_to_string(&project);
    history.begin_group().unwrap();
    history.cancel_group(&mut project).unwrap();
    assert_eq!(save_to_string(&project), begun);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 1));

    history.begin_group().unwrap();
    for start in [100, 200] {
        let command = move_clip(clips[0], tracks[1], start);
        history.do_(&mut project, command).unwrap();
    }
    history
        .do_(&mut project, move_clip(clips[1], tracks[0], 300))
        .unwrap();
    assert!(history.is_dirty());
    assert_eq!((history.undo_len(), history.redo_len()), (2, 0));
    history.cancel_group(&mut project).unwrap();
    assert_eq!(save_to_string(&project), begun);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 1));
    assert!(!history.is_dirty());
    assert!(matches!(
        history.cancel_group(&mut project),
        Err(Error::NoOpenGroup)
    ));
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.clips()[&clips[1]].start, Tick(35));
}

#[test]
fn cancelling_a_group_gives_back_several_redo_steps_in_their_order() {
    let (mut project, _, tracks, clips) = fixture(2);
    let mut history = History::new();
    for start in [11, 22, 33] {
        let command = move_clip(clips[0], tracks[0], start);
        history.do_(&mut project, command).unwrap();
    }
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[1], 777))
        .unwrap();
    assert_eq!(history.redo_len(), 0);
    history.cancel_group(&mut project).unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (1, 2));
    for start in [22, 33] {
        assert!(history.redo(&mut project).unwrap());
        assert_eq!(project.clips()[&clips[0]].start, Tick(start));
    }
    assert!(!history.redo(&mut project).unwrap());
}

#[test]
fn a_group_that_cannot_be_cancelled_is_recorded_as_a_step_with_the_error() {
    let (mut project, _, tracks, clips) = fixture(2);
    let mut history = History::new();
    history
        .do_(&mut project, move_clip(clips[1], tracks[1], 35))
        .unwrap();
    history.undo(&mut project).unwrap();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 111))
        .unwrap();
    project.remove_clip(clips[0]).unwrap();
    let before = Frozen::of(&project);
    assert!(history.cancel_group(&mut project).is_err());
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(matches!(history.end_group(), Err(Error::NoOpenGroup)));
    assert!(history.is_dirty());
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[0], 77))
        .unwrap();
    history.cancel_group(&mut project).unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
}

#[test]
fn grouped_additions_undo_in_dependency_order_and_redo_original_ids() {
    let mut project = Project::new();
    let initial = save_to_string(&project);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Main".into(),
            },
        )
        .unwrap();
    let track = project.tracks()[0].id;
    history
        .do_(
            &mut project,
            Command::AddAsset {
                rel_path: "audio/source.wav".into(),
                content_hash: "A".repeat(64),
                channels: 2,
                sample_rate: 48_000,
                frames: 1_000,
            },
        )
        .unwrap();
    let asset = *project.assets().keys().next().unwrap();
    history
        .do_(
            &mut project,
            Command::AddClip {
                track,
                asset,
                start: Tick(100),
                source_offset: 200,
                source_frames: 300,
            },
        )
        .unwrap();
    let clip = *project.clips().keys().next().unwrap();
    let next_id = project.next_id();
    let forward = save_to_string(&project);
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 1);
    for _ in 0..3 {
        history.undo(&mut project).unwrap();
        assert_eq!(project.next_id(), next_id);
        assert_eq!(save_to_string(&project), with_next_id(&initial, next_id));
        assert!(!history.is_dirty());
        history.redo(&mut project).unwrap();
        assert_eq!(save_to_string(&project), forward);
        assert_eq!(project.tracks()[0].id, track);
        assert!(project.assets().contains_key(&asset));
        assert!(project.clips().contains_key(&clip));
        assert_eq!(project.next_id(), next_id);
    }
    history.undo(&mut project).unwrap();
    history
        .do_(
            &mut project,
            Command::AddTrack {
                name: "Later".into(),
            },
        )
        .unwrap();
    assert_eq!(project.tracks()[0].id, TrackId(next_id));
    assert_eq!(project.next_id(), next_id + 1);
    assert_eq!(history.redo_len(), 0);
}

#[test]
fn failed_commands_preserve_bytes_allocator_history_and_redo() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::new();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    history.mark_saved();
    history.undo(&mut project).unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    for command in [
        move_clip(ClipId(u64::MAX), tracks[0], 10),
        move_clip(clips[0], TrackId(u64::MAX), 10),
        move_clip(clips[0], tracks[0], -1),
        Command::TrimClip {
            id: clips[0],
            start: Tick(0),
            source_offset: 9_999,
            source_frames: 2,
        },
        Command::AddAsset {
            rel_path: "../source.wav".into(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 100,
        },
        Command::RemoveClip {
            id: ClipId(u64::MAX),
        },
    ] {
        assert!(history.do_(&mut project, command).is_err());
        before.assert_unchanged(&project);
        assert_eq!(save_to_string(&project), bytes);
        assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
        assert!(history.is_dirty());
    }
    history.begin_group().unwrap();
    assert!(history
        .do_(&mut project, move_clip(clips[0], tracks[0], -1))
        .is_err());
    history.end_group().unwrap();
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    history.redo(&mut project).unwrap();
    assert!(!history.is_dirty());

    let saved = save_to_string(&project);
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 20))
        .unwrap();
    let before = Frozen::of(&project);
    assert!(history
        .do_(&mut project, move_clip(clips[0], tracks[0], -1))
        .is_err());
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (2, 0));
    assert!(history.is_dirty());
    history.end_group().unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), saved);
    assert!(!history.is_dirty());
}

#[test]
fn grouped_undo_and_redo_failures_roll_back_earlier_edits() {
    let (mut project, _, tracks, clips) = fixture(2);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[1], 111))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[0], 222))
        .unwrap();
    history.end_group().unwrap();
    let removed = project.remove_clip(clips[0]).unwrap();
    let before = Frozen::of(&project);
    assert!(history.undo(&mut project).is_err());
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
    assert!(history.is_dirty());

    project.restore_clip(removed).unwrap();
    history.undo(&mut project).unwrap();
    project.remove_clip(clips[1]).unwrap();
    let before = Frozen::of(&project);
    assert!(history.redo(&mut project).is_err());
    before.assert_unchanged(&project);
    assert_eq!((history.undo_len(), history.redo_len()), (0, 1));
    assert!(!history.is_dirty());
}

#[test]
fn a_failed_group_undo_restores_what_the_project_held_not_what_the_entry_recorded() {
    let (mut project, _, tracks, clips) = fixture(2);
    let mut history = History::new();
    history.begin_group().unwrap();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 111))
        .unwrap();
    history
        .do_(&mut project, move_clip(clips[1], tracks[1], 222))
        .unwrap();
    history.end_group().unwrap();
    project.remove_clip(clips[0]).unwrap();
    project
        .set_clip_position(clips[1], tracks[1], Tick(333))
        .unwrap();
    let before = Frozen::of(&project);

    assert!(history.undo(&mut project).is_err());
    before.assert_unchanged(&project);
    assert_eq!(project.clips()[&clips[1]].start, Tick(333));
    assert_eq!((history.undo_len(), history.redo_len()), (1, 0));
}

#[test]
fn history_limit_keeps_save_point_clean_at_retained_boundary() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::with_limit(2);
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    let saved = save_to_string(&project);
    history.mark_saved();
    for start in [20, 30] {
        history
            .do_(&mut project, move_clip(clips[0], tracks[0], start))
            .unwrap();
    }
    assert_eq!(history.undo_len(), 2);
    history.undo(&mut project).unwrap();
    history.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), saved);
    assert!(!history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    history.redo(&mut project).unwrap();
    assert!(history.is_dirty());
    history.undo(&mut project).unwrap();
    assert!(!history.is_dirty());
    history.mark_saved();
    assert!(!history.is_dirty());
}

#[test]
fn zero_limit_and_single_group_limit_drop_whole_entries() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::with_limit(0);
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 10))
        .unwrap();
    assert_eq!((history.undo_len(), history.redo_len()), (0, 0));
    assert!(history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    history.mark_saved();
    assert!(!history.is_dirty());

    let mut history = History::with_limit(1);
    history.begin_group().unwrap();
    for start in 20..=30 {
        history
            .do_(&mut project, move_clip(clips[0], tracks[0], start))
            .unwrap();
    }
    history.end_group().unwrap();
    let boundary = save_to_string(&project);
    history.begin_group().unwrap();
    for start in 40..=50 {
        history
            .do_(&mut project, move_clip(clips[1], tracks[0], start))
            .unwrap();
    }
    history.end_group().unwrap();
    assert_eq!(history.undo_len(), 1);
    history.undo(&mut project).unwrap();
    assert_eq!(save_to_string(&project), boundary);
    assert!(!history.undo(&mut project).unwrap());
}

#[test]
fn default_limit_keeps_the_latest_thousand_entries() {
    let (mut project, _, tracks, clips) = fixture(1);
    let mut history = History::default();
    history
        .do_(&mut project, move_clip(clips[0], tracks[0], 1))
        .unwrap();
    let boundary = save_to_string(&project);
    for start in 2..=1_001 {
        history
            .do_(&mut project, move_clip(clips[0], tracks[0], start))
            .unwrap();
    }
    assert_eq!(history.undo_len(), 1_000);
    for _ in 0..1_000 {
        assert!(history.undo(&mut project).unwrap());
    }
    assert_eq!(save_to_string(&project), boundary);
    assert!(history.is_dirty());
    assert!(!history.undo(&mut project).unwrap());
    assert_eq!(history.redo_len(), 1_000);
}

fn differential_run(track_count: usize) {
    {
        let (mut project, _, _, _) = fixture(track_count);
        let mut history = History::with_limit(17);
        let mut oracle = Oracle::new(Model::from_project(&project), 17);
        let mut random = SplitMix64(0x0123_4567_89ab_cdef ^ track_count as u64);
        let mut counts = [0_usize; 6];
        let mut outcomes = [[0_usize; 2]; KIND_NAMES.len()];
        for operation in 0..3_000 {
            let mut context = format!("tracks={track_count}, operation={operation}");
            let mut boundary_step = false;
            match random.choose(12) {
                0 if !oracle.grouping => {
                    history.begin_group().unwrap();
                    oracle.begin_group();
                    counts[3] += 1;
                    boundary_step = true;
                }
                1 if oracle.grouping => {
                    history.end_group().unwrap();
                    oracle.end_group();
                    counts[4] += 1;
                    boundary_step = true;
                }
                2..=3 if !oracle.grouping => {
                    assert_eq!(history.undo(&mut project).unwrap(), oracle.undo().unwrap());
                    counts[1] += 1;
                    boundary_step = true;
                }
                4..=5 if !oracle.grouping => {
                    assert_eq!(history.redo(&mut project).unwrap(), oracle.redo().unwrap());
                    counts[2] += 1;
                    boundary_step = true;
                }
                6 => {
                    history.mark_saved();
                    oracle.mark_saved();
                    counts[5] += 1;
                    boundary_step = true;
                }
                _ => {
                    let command = random_command(&project, &mut random, 0);
                    context.push_str(&format!(", command={command:?}"));
                    let applied = history.do_(&mut project, command.clone()).is_ok();
                    assert_eq!(applied, oracle.do_(&command), "{context}");
                    outcomes[command_kind(&command)][usize::from(!applied)] += 1;
                    counts[0] += 1;
                }
            }
            oracle.check_step(
                &project,
                &history,
                &context,
                boundary_step || operation % 16 == 0 || operation + 1 == 3_000,
            );
        }
        assert!(
            counts.into_iter().all(|count| count > 0),
            "counts={counts:?}"
        );
        for (kind, [applied, rejected]) in outcomes.into_iter().enumerate() {
            assert!(
                applied > 0,
                "tracks={track_count}: {} never applied",
                KIND_NAMES[kind]
            );
            assert!(
                rejected > 0 || KINDS_THAT_CANNOT_FAIL.contains(&kind),
                "tracks={track_count}: {} never rejected",
                KIND_NAMES[kind]
            );
        }
        if oracle.grouping {
            history.end_group().unwrap();
            oracle.end_group();
            oracle.check(&project, &history, "closing the last group");
        }
        while oracle.has_undo() {
            assert_eq!(history.undo(&mut project).unwrap(), oracle.undo().unwrap());
            oracle.check(&project, &history, "unwinding all undo entries");
        }
        while oracle.has_redo() {
            assert_eq!(history.redo(&mut project).unwrap(), oracle.redo().unwrap());
            oracle.check(&project, &history, "replaying all redo entries");
        }

        // Issue #12: exercise the retained save-point boundary and single-entry eviction
        // under randomized commands (beyond the 3,000-op coverage run above).
        exercise_retained_save_point_boundary(
            &mut project,
            &mut history,
            &mut oracle,
            &mut random,
            17,
        );
        assert!(
            oracle.oldest_retained_save_points_hit > 0,
            "tracks={track_count}: oldest retained save point was never hit"
        );
        assert!(
            oracle.evicted_save_points_verified > 0,
            "tracks={track_count}: evicted save point dirty check was never hit"
        );
    }
}

fn push_random_valid_entry(
    project: &mut Project,
    history: &mut History,
    oracle: &mut Oracle,
    random: &mut SplitMix64,
    allow_group: bool,
) {
    let mut attempts = 0;
    loop {
        attempts += 1;
        assert!(attempts < 10_000, "failed to generate valid history entry");
        if allow_group && random.choose(4) == 0 {
            history.begin_group().unwrap();
            oracle.begin_group();
            let mut pushed = false;
            for _ in 0..3 {
                let cmd = random_command(project, random, 0);
                let applied = history.do_(project, cmd.clone()).is_ok();
                assert_eq!(applied, oracle.do_(&cmd));
                pushed |= applied;
            }
            history.end_group().unwrap();
            oracle.end_group();
            if pushed {
                return;
            }
            continue;
        }
        let cmd = random_command(project, random, 0);
        let applied = history.do_(project, cmd.clone()).is_ok();
        assert_eq!(applied, oracle.do_(&cmd));
        if applied {
            return;
        }
    }
}

fn exercise_retained_save_point_boundary(
    project: &mut Project,
    history: &mut History,
    oracle: &mut Oracle,
    random: &mut SplitMix64,
    limit: usize,
) {
    while oracle.evictions == 0 {
        push_random_valid_entry(project, history, oracle, random, false);
    }
    history.mark_saved();
    oracle.mark_saved();
    oracle.check(project, history, "save point before retained window");

    for step in 0..limit {
        push_random_valid_entry(project, history, oracle, random, true);
        oracle.check_step(project, history, "retained window push", step + 1 == limit);
    }

    while oracle.has_undo() {
        assert_eq!(history.undo(project).unwrap(), oracle.undo().unwrap());
        oracle.check(project, history, "unwinding to oldest retained save point");
    }
    assert!(!history.is_dirty());

    while oracle.has_redo() {
        assert_eq!(history.redo(project).unwrap(), oracle.redo().unwrap());
        oracle.check(project, history, "replaying to boundary before eviction");
    }

    push_random_valid_entry(project, history, oracle, random, true);
    oracle.check(project, history, "evicting save point by one entry");
    while oracle.has_undo() {
        assert_eq!(history.undo(project).unwrap(), oracle.undo().unwrap());
        oracle.check(project, history, "unwinding past evicted save point");
    }
    assert!(history.is_dirty());
}

#[test]
fn save_point_at_oldest_retained_entry_and_single_eviction_across_limits() {
    for limit in [1_usize, 2, 5, 17] {
        let (mut project, _, _, _) = fixture(2);
        let mut history = History::with_limit(limit);
        let mut oracle = Oracle::new(Model::from_project(&project), limit);
        let mut random = SplitMix64(0x5a7e_b01d_0000_0000 ^ limit as u64);
        exercise_retained_save_point_boundary(
            &mut project,
            &mut history,
            &mut oracle,
            &mut random,
            limit,
        );
        assert!(oracle.oldest_retained_save_points_hit > 0, "limit={limit}");
        assert!(oracle.evicted_save_points_verified > 0, "limit={limit}");
    }
}

#[test]
fn naive_model_matches_history_byte_for_byte_over_3000_splitmix64_ops_from_one_track() {
    differential_run(1);
}

#[test]
fn naive_model_matches_history_byte_for_byte_over_3000_splitmix64_ops_from_two_tracks() {
    differential_run(2);
}

#[test]
fn naive_model_matches_history_byte_for_byte_over_3000_splitmix64_ops_from_three_tracks() {
    differential_run(3);
}
