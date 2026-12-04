mod common;
#[path = "common/open.rs"]
mod open;

use open::open_from_string;
use purloom_core::{
    required_reader, save_to_string, validate_project, ClipCopyMode, ClipId, Command,
    ContainerChild, ContainerId, Error, History, InvariantViolation, LaneId, LauncherSlot, NewNote,
    Note, NoteId, Project, ShareMode, Tick, TrackId,
};
use serde_json::{json, Value};

#[test]
fn audio_clip_sharing_propagates_content_detaches_on_split_and_unique_and_undoes() {
    let mut project = Project::new();
    let mut history = History::new();
    let asset = project
        .add_asset("audio/loop.wav", "a".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let t1 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "T1".into() })
            .unwrap()
            .created[0],
    );
    let t2 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "T2".into() })
            .unwrap()
            .created[0],
    );
    let c1 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddClip {
                    track: t1,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 48_000,
                },
            )
            .unwrap()
            .created[0],
    );
    assert_eq!(project.share_mode(c1), ShareMode::Independent);
    assert_eq!(required_reader(&project), 1);

    // Duplicate linked to track 2
    let dup = history
        .do_changes(
            &mut project,
            Command::DuplicateClipLinked {
                id: c1,
                track: t2,
                start: Tick(1_920),
            },
        )
        .unwrap();
    let c2 = ClipId(dup.created[0]);
    let pool = match project.share_mode(c1) {
        ShareMode::Linked(p) => p,
        ShareMode::Independent => panic!("expected c1 to be linked"),
    };
    assert_eq!(project.share_mode(c2), ShareMode::Linked(pool));
    assert_eq!(project.pool_members(pool), vec![c1, c2]);
    assert_eq!(required_reader(&project), 8);

    // Copy to launcher linked
    let slot = LauncherSlot {
        track: t1,
        scene: 0,
    };
    let lch = history
        .do_changes(
            &mut project,
            Command::CopyToLauncherMode {
                clip: c1,
                slot,
                mode: ClipCopyMode::Link,
            },
        )
        .unwrap();
    let c_launcher = ClipId(lch.created[0]);
    assert_eq!(project.share_mode(c_launcher), ShareMode::Linked(pool));

    // Trim c1 -> propagates source_offset & source_frames to c2 & c_launcher, preserving their start
    history
        .do_(
            &mut project,
            Command::TrimClip {
                id: c1,
                start: Tick(240),
                source_offset: 1_000,
                source_frames: 24_000,
            },
        )
        .unwrap();
    assert_eq!(project.audio_clip(c1).unwrap().start, Tick(240));
    assert_eq!(project.audio_clip(c2).unwrap().start, Tick(1_920));
    assert_eq!(project.audio_clip(c2).unwrap().source_offset, 1_000);
    assert_eq!(project.audio_clip(c2).unwrap().source_frames, 24_000);
    assert_eq!(project.audio_clip(c_launcher).unwrap().start, Tick::ZERO);
    assert_eq!(project.audio_clip(c_launcher).unwrap().source_offset, 1_000);

    // Stretch propagates to all 3
    history
        .do_(
            &mut project,
            Command::SetClipStretch {
                id: c2,
                length: Some(Tick(1_920)),
            },
        )
        .unwrap();
    assert_eq!(
        project.audio_clip(c1).unwrap().stretch_length,
        Some(Tick(1_920))
    );
    assert_eq!(
        project.audio_clip(c_launcher).unwrap().stretch_length,
        Some(Tick(1_920))
    );

    // Split c1 -> detaches c1 from pool, leaves c2 & c_launcher linked!
    history
        .do_(
            &mut project,
            Command::SplitStretchedClip {
                id: c1,
                at: Tick(1_200),
            },
        )
        .unwrap();
    assert_eq!(project.share_mode(c1), ShareMode::Independent);
    assert_eq!(project.share_mode(c2), ShareMode::Linked(pool));
    assert_eq!(project.share_mode(c_launcher), ShareMode::Linked(pool));
    assert_eq!(
        project.audio_clip(c2).unwrap().stretch_length,
        Some(Tick(1_920))
    );

    // MakeClipUnique on c2 -> detaches c2
    history
        .do_(&mut project, Command::MakeClipUnique { id: c2 })
        .unwrap();
    assert_eq!(project.share_mode(c2), ShareMode::Independent);
    assert_eq!(project.share_mode(c_launcher), ShareMode::Linked(pool));

    validate_project(&project).unwrap();
    let saved = save_to_string(&project);
    let loaded = open_from_string(&saved).unwrap();
    assert_eq!(loaded, project);

    // Undo everything back to c1 independent
    while history.undo(&mut project).unwrap() {}
    assert!(project.clip_pools().is_empty());
    assert!(project.clips().is_empty());
    while history.redo(&mut project).unwrap() {}
    assert_eq!(save_to_string(&project), saved);
}

#[test]
fn note_clip_sharing_cross_mode_and_edit_sync_and_undo() {
    let mut project = Project::new();
    let mut history = History::new();
    let track = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "MIDI".into(),
                },
            )
            .unwrap()
            .created[0],
    );
    let n1 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(1_920),
                },
            )
            .unwrap()
            .created[0],
    );
    let slot = LauncherSlot { track, scene: 0 };
    let n_launcher = ClipId(
        history
            .do_changes(
                &mut project,
                Command::CopyToLauncherMode {
                    clip: n1,
                    slot,
                    mode: ClipCopyMode::Link,
                },
            )
            .unwrap()
            .created[0],
    );
    let n2 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::CopyToArrangerMode {
                    slot,
                    track,
                    start: Tick(3_840),
                    mode: ClipCopyMode::Link,
                },
            )
            .unwrap()
            .created[0],
    );

    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip: n1,
                notes: vec![
                    NewNote {
                        start: Tick(0),
                        length: Tick(480),
                        key: 60,
                        velocity: 100,
                    },
                    NewNote {
                        start: Tick(480),
                        length: Tick(480),
                        key: 64,
                        velocity: 90,
                    },
                ],
            },
        )
        .unwrap();
    assert_eq!(project.note_clip(n2).unwrap().notes().len(), 2);
    assert_eq!(project.note_clip(n2).unwrap().notes()[1].key, 64);

    // EditNotes on n1 propagates to n_launcher & n2 preserving their own NoteIds
    let n1_note0 = project.note_clip(n1).unwrap().notes()[0];
    let n2_note0_id = project.note_clip(n2).unwrap().notes()[0].id;
    history
        .do_(
            &mut project,
            Command::EditNotes {
                clip: n1,
                notes: vec![Note {
                    key: 67,
                    ..n1_note0
                }],
            },
        )
        .unwrap();
    assert_eq!(project.note_clip(n2).unwrap().notes()[0].key, 67);
    assert_eq!(project.note_clip(n2).unwrap().notes()[0].id, n2_note0_id);

    // ResizeNoteClip propagates length across all 3
    history
        .do_(
            &mut project,
            Command::ResizeNoteClip {
                id: n_launcher,
                length: Tick(960),
            },
        )
        .unwrap();
    assert_eq!(project.note_clip(n1).unwrap().length, Tick(960));
    assert_eq!(project.note_clip(n2).unwrap().length, Tick(960));

    // RemoveNotes propagates
    history
        .do_(
            &mut project,
            Command::RemoveNotes {
                clip: n1,
                ids: vec![n1_note0.id],
            },
        )
        .unwrap();
    assert_eq!(project.note_clip(n2).unwrap().notes().len(), 1);
    assert_eq!(project.note_clip(n2).unwrap().notes()[0].key, 64);

    validate_project(&project).unwrap();
    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);

    // Undo and redo full cycle
    let snap = project.snapshot();
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.note_clip(n2).unwrap().notes().len(), 2);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project, snap);
}

#[test]
fn container_nesting_bounds_move_unpack_and_validation_refusals() {
    let mut project = Project::new();
    let mut history = History::new();
    let t1 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "T1".into() })
            .unwrap()
            .created[0],
    );
    let t2 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "T2".into() })
            .unwrap()
            .created[0],
    );
    let c1 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track: t1,
                    start: Tick(100),
                    length: Tick(200),
                },
            )
            .unwrap()
            .created[0],
    );
    let c2 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track: t1,
                    start: Tick(400),
                    length: Tick(300),
                },
            )
            .unwrap()
            .created[0],
    );
    let c3 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track: t1,
                    start: Tick(50),
                    length: Tick(700),
                },
            )
            .unwrap()
            .created[0],
    );

    let cont_a = ContainerId(
        history
            .do_changes(
                &mut project,
                Command::NestClipsToContainer {
                    track: t1,
                    children: vec![c1, c2],
                },
            )
            .unwrap()
            .created[0],
    );
    assert_eq!(project.container(cont_a).unwrap().start, Tick(100));
    assert_eq!(project.container(cont_a).unwrap().length, Tick(600));

    // Cannot remove clip while inside container
    assert!(matches!(
        history.do_(&mut project, Command::RemoveNoteClip { id: c1 }),
        Err(Error::ClipInContainer(id)) if id == c1
    ));

    // Cannot move child outside container bounds
    assert!(matches!(
        history.do_(
            &mut project,
            Command::MoveNoteClip {
                id: c1,
                start: Tick(50)
            }
        ),
        Err(Error::InvariantViolation(
            InvariantViolation::ContainerBounds
        ))
    ));

    // Nest container A inside outer container B
    let cont_b = ContainerId(
        history
            .do_changes(
                &mut project,
                Command::NestClipsToContainer {
                    track: t1,
                    children: vec![c3],
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddContainerChild {
                container: cont_b,
                child: ContainerChild::Container(cont_a),
            },
        )
        .unwrap();

    // Cyclic nesting (adding cont_b into cont_a) must be refused
    assert!(matches!(
        history.do_(
            &mut project,
            Command::AddContainerChild {
                container: cont_a,
                child: ContainerChild::Container(cont_b),
            }
        ),
        Err(Error::InvariantViolation(
            InvariantViolation::ContainerCycle
        ))
    ));

    // Moving outer container B to t2 shifts both cont_b, cont_a, and all descendant clips!
    history
        .do_(
            &mut project,
            Command::MoveContainer {
                id: cont_b,
                track: t2,
                start: Tick(1_050),
            },
        )
        .unwrap();
    assert_eq!(project.container(cont_b).unwrap().track, t2);
    assert_eq!(project.container(cont_a).unwrap().start, Tick(1_100));
    assert_eq!(project.note_clip(c1).unwrap().track, t2);
    assert_eq!(project.note_clip(c1).unwrap().start, Tick(1_100));
    assert_eq!(project.note_clip(c2).unwrap().start, Tick(1_400));

    // Deserialization rejects cycle & min_reader < 8
    let saved = save_to_string(&project);
    let mut bad_reader: Value = serde_json::from_str(&saved).unwrap();
    bad_reader["min_reader"] = json!(7);
    assert!(matches!(
        open_from_string(&bad_reader.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));

    // Unpack container A moves children up into container B
    history
        .do_(&mut project, Command::UnpackContainer { id: cont_a })
        .unwrap();
    assert!(project.container(cont_a).is_none());
    assert_eq!(project.container_of_clip(c1), Some(cont_b));

    // Undo unpack restores cont_a
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.container_of_clip(c1), Some(cont_a));

    validate_project(&project).unwrap();
    let _ = (LaneId(0), NoteId(0));
}

#[test]
fn duplicate_clip_linked_midway_failure_rolls_back_pool_and_next_id() {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/loop.wav", "a".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let track = project.add_track("Main").unwrap();
    let clip = project.add_clip(track, asset, Tick(0), 0, 48_000).unwrap();

    let before = project.snapshot();
    let before_bytes = save_to_string(&project);
    let before_next_id = project.next_id();

    // Missing target track fails after ensure_pool_for_source creates a pool and allocates an ID.
    assert!(matches!(
        project.apply(Command::DuplicateClipLinked {
            id: clip,
            track: TrackId(999_999),
            start: Tick(0),
        }),
        Err(Error::MissingTrack(TrackId(999_999)))
    ));
    assert_eq!(project, before);
    assert_eq!(project.next_id(), before_next_id);
    assert_eq!(save_to_string(&project), before_bytes);
    assert!(project.clip_pools().is_empty());
    assert!(project.clip_links().is_empty());
    validate_project(&project).unwrap();

    // Out-of-range start fails mid-way after ensure_pool_for_source as well.
    for bad_start in [
        Tick(purloom_core::MAX_TIME + 1),
        Tick(purloom_core::MAX_TIME),
    ] {
        assert!(project
            .apply(Command::DuplicateClipLinked {
                id: clip,
                track,
                start: bad_start,
            })
            .is_err());
        assert_eq!(project, before);
        assert_eq!(project.next_id(), before_next_id);
        assert_eq!(save_to_string(&project), before_bytes);
        validate_project(&project).unwrap();
    }

    // Subsequent allocations must not collide with any rolled-back pool ID.
    let next_track = project.add_track("Second").unwrap();
    assert_eq!(next_track.0, before_next_id);
    project
        .apply(Command::DuplicateClipLinked {
            id: clip,
            track: next_track,
            start: Tick(1_920),
        })
        .unwrap();
    validate_project(&project).unwrap();
    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);
}

#[test]
fn copy_to_launcher_mode_failure_rolls_back_pre_unlink_of_existing_slot() {
    let mut project = Project::new();
    let asset = project
        .add_asset("audio/loop.wav", "a".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let track = project.add_track("Main").unwrap();
    let clip = project.add_clip(track, asset, Tick(0), 0, 48_000).unwrap();
    let slot = LauncherSlot { track, scene: 0 };

    project
        .apply(Command::CopyToLauncherMode {
            clip,
            slot,
            mode: ClipCopyMode::Link,
        })
        .unwrap();
    let before = project.snapshot();
    let before_bytes = save_to_string(&project);
    let before_next_id = project.next_id();

    // Missing source clip fails after pre-unlinking the existing linked launcher clip.
    assert!(matches!(
        project.apply(Command::CopyToLauncherMode {
            clip: ClipId(999_999),
            slot,
            mode: ClipCopyMode::Link,
        }),
        Err(Error::MissingClip(ClipId(999_999)))
    ));
    assert_eq!(project, before);
    assert_eq!(project.next_id(), before_next_id);
    assert_eq!(save_to_string(&project), before_bytes);
    validate_project(&project).unwrap();
}

#[test]
fn unpack_container_cleans_up_empty_container_pool_and_reloads_cleanly() {
    let dir = common::TestDirectory::new();
    let path = dir.path().join("linked-container.purloom");

    let mut project = Project::new();
    let track = project.add_track("MIDI").unwrap();
    let mut history = History::new();
    let c1 = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track,
                    start: Tick(0),
                    length: Tick(480),
                },
            )
            .unwrap()
            .created[0],
    );
    let cont = ContainerId(
        history
            .do_changes(
                &mut project,
                Command::NestClipsToContainer {
                    track,
                    children: vec![c1],
                },
            )
            .unwrap()
            .created[0],
    );

    // Attach a container ClipPool in serialized form (valid v8 container pool).
    let mut value: Value = serde_json::from_str(&save_to_string(&project)).unwrap();
    let pool_id = value["next_id"].as_u64().unwrap();
    value["next_id"] = json!(pool_id + 1);
    value["clip_pools"] = json!([{ "id": pool_id, "kind": "container" }]);
    value["containers"][0]["link"] = json!(pool_id);

    let mut loaded = open_from_string(&value.to_string()).unwrap();
    assert_eq!(loaded.clip_pools().len(), 1);

    let mut unpack_history = History::new();
    let before_unpack = loaded.snapshot();
    unpack_history
        .do_(&mut loaded, Command::UnpackContainer { id: cont })
        .unwrap();
    assert!(loaded.containers().is_empty());
    assert!(loaded.clip_pools().is_empty());
    validate_project(&loaded).unwrap();

    purloom_core::save_atomic(&loaded, &path).unwrap();
    let reopened = purloom_core::open_project(&path).unwrap().project;
    assert_eq!(reopened, loaded);

    // Undo and redo preserve the container pool cleanly.
    assert!(unpack_history.undo(&mut loaded).unwrap());
    assert_eq!(loaded, before_unpack);
    validate_project(&loaded).unwrap();
    assert!(unpack_history.redo(&mut loaded).unwrap());
    assert!(loaded.clip_pools().is_empty());
    validate_project(&loaded).unwrap();
}

#[test]
fn remove_clip_cascades_take_lane_refs_and_cross_track_move_clip_rejects() {
    let dir = common::TestDirectory::new();
    let path = dir.path().join("take-lane-invariants.purloom");

    let mut project = Project::new();
    let mut history = History::new();
    let asset = project
        .add_asset("audio/take.wav", "a".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let t1 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "Vox".into() })
            .unwrap()
            .created[0],
    );
    let t2 = TrackId(
        history
            .do_changes(
                &mut project,
                Command::AddTrack {
                    name: "Other".into(),
                },
            )
            .unwrap()
            .created[0],
    );
    let take_clip = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddClip {
                    track: t1,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 48_000,
                },
            )
            .unwrap()
            .created[0],
    );
    let lane_id = LaneId(
        history
            .do_changes(
                &mut project,
                Command::AddTakeLane {
                    track: t1,
                    name: "Take 1".into(),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTakeLaneSourceClip {
                id: lane_id,
                source_clip: Some(take_clip),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetCompRegion {
                take_lane: lane_id,
                active_ranges: vec![(Tick(0), Tick(960), take_clip)],
            },
        )
        .unwrap();
    validate_project(&project).unwrap();

    // Moving a TakeLane-referenced clip to a different track must be rejected cleanly.
    let before_move = project.snapshot();
    assert!(matches!(
        history.do_(
            &mut project,
            Command::MoveClip {
                id: take_clip,
                track: t2,
                start: Tick(0),
            }
        ),
        Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange))
    ));
    assert_eq!(project, before_move);
    validate_project(&project).unwrap();

    // Moving on the same track stays valid.
    history
        .do_(
            &mut project,
            Command::MoveClip {
                id: take_clip,
                track: t1,
                start: Tick(480),
            },
        )
        .unwrap();
    validate_project(&project).unwrap();

    // Removing a TakeLane-referenced clip cascade-clears source_clip and active_ranges cleanly.
    history
        .do_(&mut project, Command::RemoveClip { id: take_clip })
        .unwrap();
    assert!(project.audio_clip(take_clip).is_none());
    let lane = project.take_lanes().get(&lane_id).unwrap();
    assert_eq!(lane.source_clip, None);
    assert!(lane.active_ranges.is_empty());
    validate_project(&project).unwrap();
    purloom_core::save_atomic(&project, &path).unwrap();
    let reopened = purloom_core::open_project(&path).unwrap().project;
    assert_eq!(reopened, project);

    // Undo restores clip, source_clip, and active_ranges cleanly.
    assert!(history.undo(&mut project).unwrap());
    assert!(project.audio_clip(take_clip).is_some());
    let lane = project.take_lanes().get(&lane_id).unwrap();
    assert_eq!(lane.source_clip, Some(take_clip));
    assert_eq!(lane.active_ranges, vec![(Tick(0), Tick(960), take_clip)]);
    validate_project(&project).unwrap();

    // Redo re-removes clip and clears TakeLane refs cleanly.
    assert!(history.redo(&mut project).unwrap());
    assert!(project.audio_clip(take_clip).is_none());
    let lane = project.take_lanes().get(&lane_id).unwrap();
    assert_eq!(lane.source_clip, None);
    assert!(lane.active_ranges.is_empty());
    validate_project(&project).unwrap();
}

#[test]
fn move_container_cross_track_rejects_take_lane_referenced_descendants_and_same_track_allows() {
    let mut project = Project::new();
    let mut history = History::new();
    let asset = project
        .add_asset("audio/takes.wav", "c".repeat(64), 2, 48_000, 96_000)
        .unwrap();
    let t1 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "T1".into() })
            .unwrap()
            .created[0],
    );
    let t2 = TrackId(
        history
            .do_changes(&mut project, Command::AddTrack { name: "T2".into() })
            .unwrap()
            .created[0],
    );

    // 1. Nested Audio take container: inner_audio_cont(take_audio) inside outer_audio_cont(sibling_audio)
    let take_audio = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddClip {
                    track: t1,
                    asset,
                    start: Tick(0),
                    source_offset: 0,
                    source_frames: 48_000,
                },
            )
            .unwrap()
            .created[0],
    );
    let sibling_audio = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddClip {
                    track: t1,
                    asset,
                    start: Tick(960),
                    source_offset: 0,
                    source_frames: 48_000,
                },
            )
            .unwrap()
            .created[0],
    );
    let audio_lane = LaneId(
        history
            .do_changes(
                &mut project,
                Command::AddTakeLane {
                    track: t1,
                    name: "Audio Take".into(),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTakeLaneSourceClip {
                id: audio_lane,
                source_clip: Some(take_audio),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetCompRegion {
                take_lane: audio_lane,
                active_ranges: vec![(Tick(0), Tick(960), take_audio)],
            },
        )
        .unwrap();

    let inner_audio_cont = ContainerId(
        history
            .do_changes(
                &mut project,
                Command::NestClipsToContainer {
                    track: t1,
                    children: vec![take_audio],
                },
            )
            .unwrap()
            .created[0],
    );
    let outer_audio_cont = ContainerId(
        history
            .do_changes(
                &mut project,
                Command::NestClipsToContainer {
                    track: t1,
                    children: vec![sibling_audio],
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::ResizeContainer {
                id: outer_audio_cont,
                length: Tick(1_920),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::MoveContainer {
                id: outer_audio_cont,
                track: t1,
                start: Tick(0),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::AddContainerChild {
                container: outer_audio_cont,
                child: ContainerChild::Container(inner_audio_cont),
            },
        )
        .unwrap();
    validate_project(&project).unwrap();

    let before_cross = project.snapshot();
    assert!(matches!(
        history.do_(
            &mut project,
            Command::MoveContainer {
                id: outer_audio_cont,
                track: t2,
                start: Tick(0),
            }
        ),
        Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange))
    ));
    assert_eq!(project, before_cross);
    validate_project(&project).unwrap();

    // Same-track MoveContainer is allowed and undo/redo preserve validity
    history
        .do_(
            &mut project,
            Command::MoveContainer {
                id: outer_audio_cont,
                track: t1,
                start: Tick(480),
            },
        )
        .unwrap();
    assert_eq!(project.audio_clip(take_audio).unwrap().start, Tick(480));
    validate_project(&project).unwrap();

    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.audio_clip(take_audio).unwrap().start, Tick(0));
    validate_project(&project).unwrap();

    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.audio_clip(take_audio).unwrap().start, Tick(480));
    validate_project(&project).unwrap();

    // 2. Nested NoteClip take container: cross-track MoveContainer must also be rejected
    let take_note = ClipId(
        history
            .do_changes(
                &mut project,
                Command::AddNoteClip {
                    track: t1,
                    start: Tick(0),
                    length: Tick(480),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::AddNotes {
                clip: take_note,
                notes: vec![NewNote {
                    start: Tick(0),
                    length: Tick(240),
                    key: 60,
                    velocity: 100,
                }],
            },
        )
        .unwrap();
    let note_lane = LaneId(
        history
            .do_changes(
                &mut project,
                Command::AddTakeLane {
                    track: t1,
                    name: "Note Take".into(),
                },
            )
            .unwrap()
            .created[0],
    );
    history
        .do_(
            &mut project,
            Command::SetTakeLaneSourceClip {
                id: note_lane,
                source_clip: Some(take_note),
            },
        )
        .unwrap();
    history
        .do_(
            &mut project,
            Command::SetCompRegion {
                take_lane: note_lane,
                active_ranges: vec![(Tick(0), Tick(480), take_note)],
            },
        )
        .unwrap();
    let note_cont = ContainerId(
        history
            .do_changes(
                &mut project,
                Command::NestClipsToContainer {
                    track: t1,
                    children: vec![take_note],
                },
            )
            .unwrap()
            .created[0],
    );
    validate_project(&project).unwrap();

    let before_note_cross = project.snapshot();
    assert!(matches!(
        history.do_(
            &mut project,
            Command::MoveContainer {
                id: note_cont,
                track: t2,
                start: Tick(0),
            }
        ),
        Err(Error::InvariantViolation(InvariantViolation::TakeLaneRange))
    ));
    assert_eq!(project, before_note_cross);
    validate_project(&project).unwrap();
}
