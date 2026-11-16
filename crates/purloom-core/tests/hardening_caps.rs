mod common;

use std::fmt::Debug;
use std::io::Write;

use common::TestDirectory;
use purloom_core::{
    open_project, save_atomic, save_to_string, validate_project, Applied, AssetId, Command, Error,
    History, InvariantViolation, OpenedProject, Project, Result, Tick, TrackId, MAX_ASSETS,
    MAX_CLIPS, MAX_PROJECT_FILE_BYTES, MAX_TRACKS,
};
use serde_json::{json, Value};

fn assert_violation<T: Debug>(result: Result<T>, expected: InvariantViolation) {
    match result {
        Err(Error::InvariantViolation(found)) => assert_eq!(found, expected),
        other => panic!("expected {expected:?}, found {other:?}"),
    }
}

fn refuse(
    project: &mut Project,
    history: &mut History,
    command: Command,
    expected: InvariantViolation,
    before: &Project,
) {
    let lengths = (history.undo_len(), history.redo_len());
    assert_violation(project.apply(command.clone()), expected);
    assert!(*project == *before, "apply left a trace");
    assert_violation(history.do_(project, command), expected);
    assert!(*project == *before, "History::do_ left a trace");
    assert_eq!(lengths, (history.undo_len(), history.redo_len()));
}

fn add_track(name: &str) -> Command {
    Command::AddTrack { name: name.into() }
}

fn add_asset(index: usize) -> Command {
    Command::AddAsset {
        rel_path: format!("extra/{index}.wav"),
        content_hash: "b".repeat(64),
        channels: 1,
        sample_rate: 48_000,
        frames: 1_000,
    }
}

fn project_with_tracks(count: usize) -> Project {
    let mut project = Project::new();
    for index in 0..count {
        project.add_track(format!("T{index}")).unwrap();
    }
    project
}

fn hostile(tracks: usize, assets: usize) -> Value {
    let mut file: Value = serde_json::from_str(&save_to_string(&Project::new())).unwrap();
    let mix = json!({"gain": 1.0, "pan": 0.0, "mute": false, "solo": false});
    file["tracks"] = (0..tracks)
        .map(|index| json!({"id": 1 + index, "name": format!("T{index}"), "mix": mix, "devices": []}))
        .collect();
    file["assets"] = (0..assets)
        .map(|index| {
            json!({
                "id": 1 + tracks + index,
                "rel_path": format!("audio/{index}.wav"),
                "content_hash": "a".repeat(64),
                "channels": 1,
                "sample_rate": 48_000,
                "frames": 1_000,
            })
        })
        .collect();
    file["next_id"] = json!(1 + tracks + assets);
    file
}

fn open(directory: &TestDirectory, file: &Value) -> Result<OpenedProject> {
    let path = directory.path().join("hostile.purloom");
    std::fs::write(&path, serde_json::to_string(file).unwrap()).unwrap();
    open_project(&path)
}

fn walk_undo_and_redo_at_the_cap(
    project: &mut Project,
    remove: Command,
    add: Command,
    count: fn(&Project) -> usize,
    cap: usize,
) {
    let mut history = History::new();
    let mut counts = Vec::new();
    history.do_(project, remove).unwrap();
    counts.push(count(project));
    history.do_(project, add).unwrap();
    counts.push(count(project));
    for _ in 0..2 {
        history.undo(project).unwrap();
        counts.push(count(project));
    }
    for _ in 0..2 {
        history.redo(project).unwrap();
        counts.push(count(project));
    }
    assert_eq!(counts, [cap - 1, cap, cap - 1, cap, cap - 1, cap]);
}

fn stale_replay_is_refused(full: &mut Project, applied: &Applied, expected: InvariantViolation) {
    let before = full.snapshot();
    assert_violation(applied.redo(full), expected);
    assert!(*full == before, "a stale replay left a trace");
}

#[test]
fn the_track_cap_admits_the_limit_and_refuses_one_more_without_a_trace() {
    let mut project = project_with_tracks(MAX_TRACKS - 1);
    let mut history = History::new();
    let before = project.snapshot();
    let batch = Command::Batch(vec![add_track("fits"), add_track("one too many")]);
    refuse(
        &mut project,
        &mut history,
        batch,
        InvariantViolation::TrackCount,
        &before,
    );
    validate_project(&project).unwrap();
    assert_eq!(project.tracks().len(), MAX_TRACKS - 1);

    history.do_(&mut project, add_track("last")).unwrap();
    assert_eq!(project.tracks().len(), MAX_TRACKS);
    let full = project.snapshot();
    for command in [
        add_track("over"),
        Command::Batch(vec![add_track("over")]),
        Command::Batch(vec![
            Command::RenameTrack {
                id: full.tracks()[0].id,
                name: "renamed".into(),
            },
            add_track("over"),
        ]),
    ] {
        refuse(
            &mut project,
            &mut history,
            command,
            InvariantViolation::TrackCount,
            &full,
        );
    }
    assert_violation(project.add_track("over"), InvariantViolation::TrackCount);
    assert!(project == full);
    assert_eq!(history.undo_len(), 1);
}

#[test]
fn undo_and_redo_never_carry_the_tracks_past_the_cap() {
    let mut project = project_with_tracks(MAX_TRACKS);
    let last = project.tracks()[MAX_TRACKS - 1].id;
    walk_undo_and_redo_at_the_cap(
        &mut project,
        Command::RemoveTrack { id: last },
        add_track("again"),
        |project| project.tracks().len(),
        MAX_TRACKS,
    );
    let applied = Project::new().apply(add_track("elsewhere")).unwrap();
    stale_replay_is_refused(&mut project, &applied, InvariantViolation::TrackCount);
}

#[test]
fn the_asset_cap_admits_the_limit_and_refuses_one_more_without_a_trace() {
    let directory = TestDirectory::new();
    let mut project = open(&directory, &hostile(1, MAX_ASSETS - 1))
        .unwrap()
        .project;
    let mut history = History::new();
    let before = project.snapshot();
    let batch = Command::Batch(vec![add_asset(0), add_asset(1)]);
    refuse(
        &mut project,
        &mut history,
        batch,
        InvariantViolation::AssetCount,
        &before,
    );
    validate_project(&project).unwrap();

    history.do_(&mut project, add_asset(2)).unwrap();
    assert_eq!(project.assets().len(), MAX_ASSETS);
    let full = project.snapshot();
    for command in [add_asset(3), Command::Batch(vec![add_asset(3)])] {
        refuse(
            &mut project,
            &mut history,
            command,
            InvariantViolation::AssetCount,
            &full,
        );
    }
    assert_violation(
        project.add_asset("extra/direct.wav", "c".repeat(64), 1, 48_000, 1),
        InvariantViolation::AssetCount,
    );
    assert!(project == full);

    let removable = *project.assets().keys().next().unwrap();
    walk_undo_and_redo_at_the_cap(
        &mut project,
        Command::RemoveAsset { id: removable },
        add_asset(4),
        |project| project.assets().len(),
        MAX_ASSETS,
    );
    let applied = Project::new().apply(add_asset(5)).unwrap();
    stale_replay_is_refused(&mut project, &applied, InvariantViolation::AssetCount);
}

#[test]
fn a_file_over_a_cap_is_refused_before_any_entity_is_checked() {
    let directory = TestDirectory::new();
    for (tracks, assets) in [(MAX_TRACKS, 1), (1, MAX_ASSETS)] {
        let loaded = open(&directory, &hostile(tracks, assets)).unwrap().project;
        assert_eq!(
            (loaded.tracks().len(), loaded.assets().len()),
            (tracks, assets)
        );
    }
    let mut tracks = hostile(MAX_TRACKS + 1, 1);
    tracks["tracks"][MAX_TRACKS - 1]["mix"]["gain"] = json!(99.0);
    assert_violation(open(&directory, &tracks), InvariantViolation::TrackCount);
    tracks["tracks"].as_array_mut().unwrap().pop();
    assert_violation(open(&directory, &tracks), InvariantViolation::MixGain);
    let mut assets = hostile(1, MAX_ASSETS + 1);
    assets["assets"][MAX_ASSETS - 1]["id"] = assets["assets"][0]["id"].clone();
    assert_violation(open(&directory, &assets), InvariantViolation::AssetCount);
    assets["assets"].as_array_mut().unwrap().pop();
    assert!(matches!(
        open(&directory, &assets),
        Err(Error::DuplicateId { .. })
    ));
}

fn clip_command(tracks: &[TrackId], asset: AssetId, index: usize) -> Command {
    Command::AddClip {
        track: tracks[index % tracks.len()],
        asset,
        start: Tick(index as i64),
        source_offset: 0,
        source_frames: 1,
    }
}

#[test]
fn the_clip_cap_admits_the_limit_and_refuses_one_more_without_a_trace() {
    let mut project = project_with_tracks(16);
    project
        .add_asset("audio/a.wav", "a".repeat(64), 1, 48_000, 1_000)
        .unwrap();
    let track_ids: Vec<_> = project.tracks().iter().map(|track| track.id).collect();
    let asset = *project.assets().keys().next().unwrap();
    for index in 0..MAX_CLIPS - 1 {
        let track = track_ids[index % track_ids.len()];
        project
            .add_clip(track, asset, Tick(index as i64), 0, 1)
            .unwrap();
    }
    let mut history = History::new();
    let below = project.snapshot();
    let batch = Command::Batch(vec![
        clip_command(&track_ids, asset, 1),
        clip_command(&track_ids, asset, 2),
    ]);
    refuse(
        &mut project,
        &mut history,
        batch,
        InvariantViolation::ClipCount,
        &below,
    );
    validate_project(&project).unwrap();
    drop(below);

    history
        .do_(&mut project, clip_command(&track_ids, asset, 3))
        .unwrap();
    assert_eq!(project.clips().len(), MAX_CLIPS);
    let full = project.snapshot();
    let first = *project.clips().keys().next().unwrap();
    for command in [
        clip_command(&track_ids, asset, 4),
        Command::Batch(vec![clip_command(&track_ids, asset, 4)]),
        Command::Batch(vec![
            Command::MoveClip {
                id: first,
                track: track_ids[1],
                start: Tick(7),
            },
            clip_command(&track_ids, asset, 4),
        ]),
    ] {
        refuse(
            &mut project,
            &mut history,
            command,
            InvariantViolation::ClipCount,
            &full,
        );
    }
    assert_violation(
        project.add_clip(track_ids[0], asset, Tick(5), 0, 1),
        InvariantViolation::ClipCount,
    );
    assert!(project == full);
    drop(full);

    walk_undo_and_redo_at_the_cap(
        &mut project,
        Command::RemoveClip { id: first },
        clip_command(&track_ids, asset, 5),
        |project| project.clips().len(),
        MAX_CLIPS,
    );
    let mut elsewhere = project_with_tracks(1);
    let small = elsewhere
        .add_asset("audio/b.wav", "b".repeat(64), 1, 48_000, 10)
        .unwrap();
    let track = elsewhere.tracks()[0].id;
    let applied = elsewhere
        .apply(Command::AddClip {
            track,
            asset: small,
            start: Tick(0),
            source_offset: 0,
            source_frames: 1,
        })
        .unwrap();
    stale_replay_is_refused(&mut project, &applied, InvariantViolation::ClipCount);
}

#[test]
fn the_caps_have_the_documented_values() {
    assert_eq!(MAX_TRACKS, 4_096);
    assert_eq!(MAX_CLIPS, 2_000_000);
    assert_eq!(MAX_ASSETS, 100_000);
    assert_eq!(MAX_PROJECT_FILE_BYTES, 512 * 1024 * 1024);
}

#[test]
fn a_file_over_the_size_cap_is_refused_from_its_metadata_and_never_read() {
    let directory = TestDirectory::new();
    let path = directory.path().join("sparse.purloom");
    let mut file = std::fs::File::create(&path).unwrap();
    file.write_all(&[0xFF]).unwrap();
    file.set_len(MAX_PROJECT_FILE_BYTES + 1).unwrap();
    drop(file);
    assert_violation(open_project(&path), InvariantViolation::FileSize);
    assert_violation(
        save_atomic(&Project::new(), &path),
        InvariantViolation::FileSize,
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().len(),
        MAX_PROJECT_FILE_BYTES + 1
    );
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}

#[test]
fn a_hostile_format_value_is_reported_bounded_and_without_control_characters() {
    let directory = TestDirectory::new();
    let mut file: Value = serde_json::from_str(&save_to_string(&Project::new())).unwrap();
    let mut found = |format: String| {
        file["format"] = Value::String(format);
        match open(&directory, &file) {
            Err(Error::InvalidFormat { found }) => found,
            other => panic!("expected InvalidFormat, found {other:?}"),
        }
    };
    let escape = found(format!("\u{1b}[2J{}", "x".repeat(1_000_000)));
    assert_eq!(escape, format!("\u{FFFD}[2J{}…", "x".repeat(60)));
    assert_eq!(found("y".repeat(64)), "y".repeat(64));
    assert_eq!(found("y".repeat(65)), format!("{}…", "y".repeat(64)));
    assert_eq!(found("音".repeat(64)), "音".repeat(64));
    assert_eq!(found("音".repeat(65)), format!("{}…", "音".repeat(64)));
    for code in (0..=0x1F_u32).chain(0x7F..=0x9F) {
        let control = char::from_u32(code).unwrap();
        assert_eq!(found(format!("a{control}b")), "a\u{FFFD}b", "U+{code:04X}");
    }
    assert_eq!(found("other-project".into()), "other-project");
}

#[test]
fn every_new_refusal_states_the_limit_it_enforces() {
    let cases = [
        (
            InvariantViolation::TrackCount,
            "TrackCount (a project holds at most 4096 tracks)",
        ),
        (
            InvariantViolation::ClipCount,
            "ClipCount (a project holds at most 2000000 clips)",
        ),
        (
            InvariantViolation::AssetCount,
            "AssetCount (a project holds at most 100000 assets)",
        ),
        (
            InvariantViolation::FileSize,
            "FileSize (a project file holds at most 536870912 bytes)",
        ),
        (
            InvariantViolation::TrackName,
            "TrackName (1 to 128 characters, no control, direction or zero-width characters, not blank)",
        ),
    ];
    for (violation, text) in cases {
        assert_eq!(
            Error::InvariantViolation(violation).to_string(),
            format!("project invariant violated: {text}")
        );
    }
}

#[test]
fn a_file_below_the_size_cap_still_opens_and_saves_over_an_existing_one() {
    let directory = TestDirectory::new();
    let path = directory.path().join("ordinary.purloom");
    save_atomic(&project_with_tracks(3), &path).unwrap();
    save_atomic(&project_with_tracks(4), &path).unwrap();
    assert_eq!(open_project(&path).unwrap().project.tracks().len(), 4);
}
