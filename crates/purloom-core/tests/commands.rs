mod common;
#[path = "common/frozen.rs"]
mod frozen;
#[path = "common/open.rs"]
mod project_open;

use frozen::Frozen;
use purloom_core::{
    save_to_string, AssetId, ClipId, Command, Error, InvariantViolation, LoopRange, Project, Tick,
    TrackId, MAX_TIME,
};
use serde_json::{json, Value};

fn fixture() -> (Project, AssetId, TrackId, TrackId, ClipId) {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/source.wav", "a".repeat(64), 2, 48_000, 10_000)
        .unwrap();
    let first = project.add_track("First").unwrap();
    let second = project.add_track("Second").unwrap();
    let clip = project.add_clip(first, asset, Tick(10), 20, 30).unwrap();
    (project, asset, first, second, clip)
}

fn range(start: i64, end: i64) -> Option<LoopRange> {
    Some(LoopRange {
        start: Tick(start),
        end: Tick(end),
    })
}

fn expected_with_next_id(saved: &str, next_id: u64) -> String {
    let mut value: Value = serde_json::from_str(saved).unwrap();
    value["next_id"] = json!(next_id);
    save_to_string(&project_open::open_from_string(&value.to_string()).unwrap())
}

fn check_round_trip(mut project: Project, command: Command, allocates: bool) {
    let original = Frozen::of(&project);
    let before = original.bytes().to_owned();
    let applied = project.apply(command).unwrap();
    let forward = Frozen::of(&project);
    let after = forward.bytes().to_owned();
    let high_water = original.next_id() + u64::from(allocates);
    assert_eq!(project.next_id(), high_water);

    applied.undo(&mut project).unwrap();

    assert_eq!(project.next_id(), high_water);
    assert_eq!(project.assets(), original.assets());
    assert_eq!(project.tracks(), original.tracks());
    assert_eq!(project.clips(), original.clips());
    let expected = if allocates {
        expected_with_next_id(&before, high_water)
    } else {
        before
    };
    assert_eq!(save_to_string(&project).as_bytes(), expected.as_bytes());
    project.check_index().unwrap();
    for track in original.tracks() {
        let listed: Vec<_> = project.clips_on_track(track.id).copied().collect();
        assert_eq!(listed, original.clips_on_track(track.id));
        assert_eq!(
            project
                .visible_clips(track.id, Tick(i64::MIN), Tick(i64::MAX))
                .into_iter()
                .copied()
                .collect::<Vec<_>>(),
            original.overlaps(track.id)
        );
    }

    applied.redo(&mut project).unwrap();

    forward.assert_unchanged(&project);
    assert_eq!(save_to_string(&project).as_bytes(), after.as_bytes());
    assert_eq!(project.next_id(), high_water);
}

#[test]
fn add_track_has_an_exact_inverse_without_rewinding_ids() {
    let (project, _, _, _, _) = fixture();
    check_round_trip(
        project,
        Command::AddTrack {
            name: "Added".into(),
        },
        true,
    );
}

#[test]
fn add_asset_has_an_exact_inverse_without_rewinding_ids() {
    let (project, _, _, _, _) = fixture();
    check_round_trip(
        project,
        Command::AddAsset {
            rel_path: "audio/added.wav".into(),
            content_hash: "B".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 2_000,
        },
        true,
    );
}

#[test]
fn add_clip_has_an_exact_inverse_without_rewinding_ids() {
    let (project, asset, _, second, _) = fixture();
    check_round_trip(
        project,
        Command::AddClip {
            track: second,
            asset,
            start: Tick(MAX_TIME - 8),
            source_offset: 100,
            source_frames: 200,
        },
        true,
    );
}

#[test]
fn remove_clip_restores_every_field_and_exact_bytes() {
    let (project, _, _, _, id) = fixture();
    check_round_trip(project, Command::RemoveClip { id }, false);
}

#[test]
fn move_clip_restores_track_and_start_and_exact_bytes() {
    let (project, _, _, second, id) = fixture();
    check_round_trip(
        project,
        Command::MoveClip {
            id,
            track: second,
            start: Tick(MAX_TIME - 2),
        },
        false,
    );
}

#[test]
fn trim_clip_restores_source_range_and_timeline_start_and_exact_bytes() {
    let (project, _, _, _, id) = fixture();
    check_round_trip(
        project,
        Command::TrimClip {
            id,
            start: Tick(90),
            source_offset: 8_000,
            source_frames: 2_000,
        },
        false,
    );
}

#[test]
fn set_loop_range_has_an_exact_inverse_for_every_transition() {
    for (before, after) in [
        (None, range(10, 500)),
        (range(10, 500), range(0, MAX_TIME)),
        (range(10, 500), None),
    ] {
        let (mut project, _, _, _, _) = fixture();
        project.apply(Command::SetLoopRange(before)).unwrap();
        check_round_trip(project, Command::SetLoopRange(after), false);
    }
}

#[test]
fn undoing_additions_never_reuses_an_id_for_any_entity_kind() {
    let (mut project, asset, first, _, _) = fixture();
    for command in [
        Command::AddTrack { name: "A".into() },
        Command::AddAsset {
            rel_path: "a.wav".into(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 100,
        },
        Command::AddClip {
            track: first,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: 1,
        },
    ] {
        let issued = project.next_id();
        let applied = project.apply(command.clone()).unwrap();
        applied.undo(&mut project).unwrap();
        assert_eq!(project.next_id(), issued + 1);
        let later = project.apply(command).unwrap();
        assert_eq!(project.next_id(), issued + 2);
        later.undo(&mut project).unwrap();
        applied.redo(&mut project).unwrap();
        assert_eq!(project.next_id(), issued + 2);
        assert!(
            project.assets().contains_key(&AssetId(issued))
                || project
                    .tracks()
                    .iter()
                    .any(|track| track.id == TrackId(issued))
                || project.clips().contains_key(&ClipId(issued))
        );
        applied.undo(&mut project).unwrap();
    }
}

#[test]
fn undo_add_track_refuses_references_and_preserves_track_order() {
    let (mut project, asset, _, _, _) = fixture();
    let id = TrackId(project.next_id());
    let applied = project
        .apply(Command::AddTrack {
            name: "Added".into(),
        })
        .unwrap();
    let later = project.add_track("Later").unwrap();
    let clip = project.add_clip(id, asset, Tick(0), 0, 1).unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    assert!(matches!(
        applied.undo(&mut project),
        Err(Error::TrackInUse(actual)) if actual == id
    ));
    before.assert_unchanged(&project);
    assert_eq!(save_to_string(&project), bytes);
    project.remove_clip(clip).unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    applied.undo(&mut project).unwrap();
    assert_eq!(project.tracks().last().unwrap().id, later);
    applied.redo(&mut project).unwrap();
    before.assert_unchanged(&project);
    assert_eq!(save_to_string(&project), bytes);
}

#[test]
fn undo_add_asset_refuses_references_without_mutation() {
    let (mut project, _, first, _, _) = fixture();
    let id = AssetId(project.next_id());
    let applied = project
        .apply(Command::AddAsset {
            rel_path: "added.wav".into(),
            content_hash: "b".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 100,
        })
        .unwrap();
    let clip = project.add_clip(first, id, Tick(0), 0, 1).unwrap();
    let before = Frozen::of(&project);
    let bytes = save_to_string(&project);
    assert!(matches!(
        applied.undo(&mut project),
        Err(Error::AssetInUse(actual)) if actual == id
    ));
    before.assert_unchanged(&project);
    assert_eq!(save_to_string(&project), bytes);
    project.remove_clip(clip).unwrap();
    let before = Frozen::of(&project);
    applied.undo(&mut project).unwrap();
    applied.redo(&mut project).unwrap();
    before.assert_unchanged(&project);
}

fn assert_failed_apply_is_atomic(project: &mut Project, command: Command) {
    let before = Frozen::of(project);
    let bytes = save_to_string(project);
    assert!(project.apply(command).is_err());
    before.assert_unchanged(project);
    assert_eq!(save_to_string(project).as_bytes(), bytes.as_bytes());
    assert_eq!(project.next_id(), before.next_id());
}

#[test]
fn invalid_add_asset_commands_are_atomic() {
    let (mut project, _, _, _, _) = fixture();
    for (rel_path, content_hash, channels, frames) in [
        ("../bad.wav", "a".repeat(64), 1, 100),
        ("a.wav", "bad".into(), 1, 100),
        ("a.wav", "a".repeat(64), 0, 100),
        ("a.wav", "a".repeat(64), 1, -1),
    ] {
        assert_failed_apply_is_atomic(
            &mut project,
            Command::AddAsset {
                rel_path: rel_path.into(),
                content_hash,
                channels,
                sample_rate: 48_000,
                frames,
            },
        );
    }
}

#[test]
fn invalid_loop_ranges_are_refused_and_the_edges_are_accepted() {
    let (mut project, _, _, _, _) = fixture();
    project
        .apply(Command::SetLoopRange(range(10, 500)))
        .unwrap();
    for (start, end) in [
        (5, 5),
        (6, 5),
        (-1, 5),
        (i64::MIN, 0),
        (0, MAX_TIME + 1),
        (MAX_TIME, MAX_TIME),
        (MAX_TIME, MAX_TIME + 1),
        (0, i64::MAX),
    ] {
        assert_failed_apply_is_atomic(&mut project, Command::SetLoopRange(range(start, end)));
        assert!(matches!(
            project.apply(Command::SetLoopRange(range(start, end))),
            Err(Error::InvariantViolation(InvariantViolation::LoopRange))
        ));
        assert_eq!(project.loop_range(), range(10, 500));
    }
    for (start, end) in [(0, 1), (MAX_TIME - 1, MAX_TIME), (0, MAX_TIME)] {
        project
            .apply(Command::SetLoopRange(range(start, end)))
            .unwrap();
        assert_eq!(project.loop_range(), range(start, end));
    }
}

#[test]
fn a_failing_command_rolls_a_loop_range_back_inside_a_batch() {
    let (mut project, _, _, _, _) = fixture();
    project
        .apply(Command::SetLoopRange(range(10, 500)))
        .unwrap();
    for failing in [
        Command::RemoveClip { id: ClipId(999) },
        Command::SetLoopRange(range(7, 7)),
    ] {
        let batch = Command::Batch(vec![Command::SetLoopRange(range(20, 900)), failing]);
        assert_failed_apply_is_atomic(&mut project, batch);
        assert_eq!(project.loop_range(), range(10, 500));
    }
    let applied = project
        .apply(Command::Batch(vec![
            Command::SetLoopRange(range(20, 900)),
            Command::SetLoopRange(None),
            Command::SetLoopRange(range(30, 40)),
        ]))
        .unwrap();
    assert_eq!(project.loop_range(), range(30, 40));
    applied.undo(&mut project).unwrap();
    assert_eq!(project.loop_range(), range(10, 500));
}

#[test]
fn invalid_clip_commands_are_atomic() {
    let (mut project, asset, first, second, id) = fixture();
    for (track, asset, start, source_offset, source_frames) in [
        (TrackId(999), asset, Tick(0), 0, 1),
        (first, AssetId(999), Tick(0), 0, 1),
        (first, asset, Tick(-1), 0, 1),
        (first, asset, Tick(MAX_TIME + 1), 0, 1),
        (first, asset, Tick(MAX_TIME - 1), 0, 100),
        (first, asset, Tick(0), -1, 1),
        (first, asset, Tick(0), 0, 0),
        (first, asset, Tick(0), 0, -1),
        (first, asset, Tick(0), 9_999, 2),
        (first, asset, Tick(0), i64::MAX, 1),
        (first, asset, Tick(0), 1, i64::MAX),
    ] {
        assert_failed_apply_is_atomic(
            &mut project,
            Command::AddClip {
                track,
                asset,
                start,
                source_offset,
                source_frames,
            },
        );
    }
    for command in [
        Command::RemoveClip { id: ClipId(999) },
        Command::MoveClip {
            id: ClipId(999),
            track: first,
            start: Tick(0),
        },
        Command::MoveClip {
            id,
            track: TrackId(999),
            start: Tick(0),
        },
        Command::MoveClip {
            id,
            track: second,
            start: Tick(-1),
        },
        Command::TrimClip {
            id: ClipId(999),
            start: Tick(0),
            source_offset: 0,
            source_frames: 1,
        },
    ] {
        assert_failed_apply_is_atomic(&mut project, command);
    }
    for (start, source_offset, source_frames) in [
        (Tick(-1), 0, 1),
        (Tick(MAX_TIME + 1), 0, 1),
        (Tick(MAX_TIME - 1), 0, 100),
        (Tick(0), -1, 1),
        (Tick(0), 0, 0),
        (Tick(0), 0, -1),
        (Tick(0), 9_999, 2),
        (Tick(0), i64::MAX, 1),
        (Tick(0), 1, i64::MAX),
    ] {
        assert_failed_apply_is_atomic(
            &mut project,
            Command::TrimClip {
                id,
                start,
                source_offset,
                source_frames,
            },
        );
    }
}

#[test]
fn apply_preserves_typed_errors() {
    let (mut project, _, first, _, _) = fixture();
    assert!(matches!(
        project.apply(Command::RemoveClip { id: ClipId(999) }),
        Err(Error::MissingClip(ClipId(999)))
    ));
    assert!(matches!(
        project.apply(Command::MoveClip {
            id: ClipId(999),
            track: first,
            start: Tick(0)
        }),
        Err(Error::MissingClip(ClipId(999)))
    ));
    assert!(matches!(
        project.apply(Command::AddAsset {
            rel_path: "../bad.wav".into(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 100,
        }),
        Err(Error::InvariantViolation(InvariantViolation::AssetPath))
    ));
}

#[test]
fn allocator_exhaustion_makes_every_add_command_atomic() {
    let (project, asset, first, _, _) = fixture();
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    value["next_id"] = json!(u64::MAX);
    let mut project = project_open::open_from_string(&value.to_string()).unwrap();
    for command in [
        Command::AddTrack {
            name: "Full".into(),
        },
        Command::AddAsset {
            rel_path: "a.wav".into(),
            content_hash: "a".repeat(64),
            channels: 1,
            sample_rate: 48_000,
            frames: 100,
        },
        Command::AddClip {
            track: first,
            asset,
            start: Tick(0),
            source_offset: 0,
            source_frames: 1,
        },
    ] {
        let before = Frozen::of(&project);
        let bytes = save_to_string(&project);
        assert!(matches!(project.apply(command), Err(Error::IdExhausted)));
        before.assert_unchanged(&project);
        assert_eq!(save_to_string(&project), bytes);
    }
}

#[test]
fn duplicate_inverse_and_redo_restores_fail_atomically() {
    let (mut project, _, _, _, id) = fixture();
    let removed = project.apply(Command::RemoveClip { id }).unwrap();
    removed.undo(&mut project).unwrap();
    let before = Frozen::of(&project);
    assert!(matches!(
        removed.undo(&mut project),
        Err(Error::DuplicateId { .. })
    ));
    before.assert_unchanged(&project);
    let added = project
        .apply(Command::AddTrack {
            name: "Added".into(),
        })
        .unwrap();
    let before = Frozen::of(&project);
    assert!(matches!(
        added.redo(&mut project),
        Err(Error::DuplicateId { .. })
    ));
    before.assert_unchanged(&project);
}
