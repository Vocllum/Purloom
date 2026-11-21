mod common;
#[path = "common/open.rs"]
mod open;

use std::fs;

use common::TestDirectory;
use open::open_from_string;
use purloom_core::{
    open_project, required_reader, save_atomic, save_to_string, validate_project, ClipId, Command,
    Error, History, InvariantViolation, LauncherSlot, Project, Tick, MAX_TIME,
};
use serde_json::{json, Value};

fn fixture() -> (Project, ClipId) {
    let mut project = Project::new();
    let track = project.add_track("Audio").unwrap();
    let asset = project
        .add_asset("take.wav", "a".repeat(64), 2, 48_000, 72_000)
        .unwrap();
    let id = project
        .add_clip(track, asset, Tick(600), 8_000, 48_000)
        .unwrap();
    (project, id)
}

fn set(id: ClipId, length: Option<i64>) -> Command {
    Command::SetClipStretch {
        id,
        length: length.map(Tick),
    }
}

#[test]
fn crop_split_move_and_copies_keep_musical_length_source_and_ids_through_history() {
    let (mut project, id) = fixture();
    let native = project.clips()[&id];
    let mut history = History::new();
    assert_eq!(project.clip_end(id), Some(Tick(2_520)));
    let applied = history
        .commit_changes(&mut project, set(id, Some(2_400)))
        .unwrap()
        .unwrap();
    assert_eq!(applied.tracks, [native.track].into());
    assert!(applied.created.is_empty());
    assert_eq!(project.clip_end(id), Some(Tick(3_000)));
    assert_eq!(
        project
            .audio_clip(id)
            .unwrap()
            .stretch_source_frame_at(Tick(1_200)),
        Some(20_000)
    );
    assert!(history
        .commit_changes(&mut project, set(id, Some(2_400)))
        .unwrap()
        .is_none());
    let before = project.snapshot();
    let old_trim = Command::TrimClip {
        id,
        start: Tick(600),
        source_offset: 12_000,
        source_frames: 36_000,
    };
    assert!(
        matches!(history.do_(&mut project, old_trim), Err(Error::StretchedClipTrim(found)) if found == id)
    );
    for length in [0, -1, MAX_TIME] {
        assert!(history.do_(&mut project, set(id, Some(length))).is_err());
    }
    let invalid = Command::SplitStretchedClip {
        id,
        at: Tick(3_000),
    };
    assert!(history.do_(&mut project, invalid).is_err());
    assert_eq!(project, before);

    let clipped = Command::CropStretchedClip {
        id,
        start: Tick(1_200),
        end: Tick(2_400),
    };
    history.do_(&mut project, clipped).unwrap();
    let cropped = *project.audio_clip(id).unwrap();
    assert_eq!(
        (
            cropped.start,
            cropped.source_offset,
            cropped.source_frames,
            cropped.stretch_length
        ),
        (Tick(1_200), 20_000, 24_000, Some(Tick(1_200)))
    );
    let split = Command::SplitStretchedClip {
        id,
        at: Tick(1_800),
    };
    let right = ClipId(
        history
            .commit_changes(&mut project, split)
            .unwrap()
            .unwrap()
            .created[0],
    );
    assert_eq!(project.clip_end(id), Some(Tick(1_800)));
    assert_eq!(project.clip_end(right), Some(Tick(2_400)));
    assert_eq!(project.audio_clip(id).unwrap().source_frames, 12_000);
    let second = *project.audio_clip(right).unwrap();
    assert_eq!(
        (second.source_offset, second.source_frames, second.asset),
        (32_000, 12_000, native.asset)
    );
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.audio_clip(id), Some(&cropped));
    assert_eq!(project.audio_clip(right), None);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.audio_clip(right), Some(&second));

    let track = project.add_track("Other").unwrap();
    history
        .do_(
            &mut project,
            Command::MoveClip {
                id: right,
                track,
                start: Tick(4_000),
            },
        )
        .unwrap();
    assert_eq!(project.clip_end(right), Some(Tick(4_600)));
    let slot = LauncherSlot {
        track: native.track,
        scene: 2,
    };
    history
        .do_(&mut project, Command::CopyToLauncher { clip: right, slot })
        .unwrap();
    let launcher = project.launcher_slots()[&slot].id();
    assert_ne!(launcher, right);
    assert_eq!(project.launcher_length(slot), Some(Tick(600)));
    assert_eq!(
        project.audio_clip(launcher).unwrap().source_offset,
        second.source_offset
    );
    history.do_(&mut project, set(launcher, Some(720))).unwrap();
    assert_eq!(project.launcher_slots()[&slot].id(), launcher);
    let copy = Command::CopyToArranger {
        slot,
        track,
        start: Tick(5_000),
    };
    let new = ClipId(
        history
            .commit_changes(&mut project, copy)
            .unwrap()
            .unwrap()
            .created[0],
    );
    assert_eq!(project.clip_end(new), Some(Tick(5_720)));
    assert_eq!(
        project.audio_clip(new).unwrap().source_offset,
        second.source_offset
    );
    history.do_(&mut project, set(new, None)).unwrap();
    assert_eq!(project.clip_end(new), Some(Tick(5_480)));
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.clip_end(new), Some(Tick(5_720)));
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.clip_end(new), Some(Tick(5_480)));
    validate_project(&project).unwrap();
}

#[test]
fn only_a_persisted_stretch_requires_six_including_a_launcher_only_stretch() {
    let (mut project, id) = fixture();
    let path = TestDirectory::new();
    let file = path.path().join("project.purloom");
    let raw = save_to_string(&project);
    assert_eq!(required_reader(&project), 1);
    assert!(!raw.contains("stretch_length"));
    project.apply(set(id, Some(2_880))).unwrap();
    save_atomic(&project, &file).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let arranged: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        (
            arranged["version"].as_u64(),
            arranged["min_reader"].as_u64()
        ),
        (Some(6), Some(6))
    );
    assert_eq!(arranged["clips"][0]["stretch_length"], json!(2_880));
    assert_eq!(open_project(&file).unwrap().project, project);
    save_atomic(&project, &file).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    for length in [0, -8, MAX_TIME] {
        let mut malformed = arranged.clone();
        malformed["clips"][0]["stretch_length"] = json!(length);
        assert!(open_from_string(&malformed.to_string()).is_err());
    }
    let mut downgrade = arranged;
    downgrade["min_reader"] = json!(5);
    assert!(matches!(
        open_from_string(&downgrade.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));
    project.apply(set(id, None)).unwrap();
    save_atomic(&project, &file).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), raw);

    let slot = LauncherSlot {
        track: project.clips()[&id].track,
        scene: 0,
    };
    project
        .apply(Command::CopyToLauncher { clip: id, slot })
        .unwrap();
    assert_eq!(required_reader(&project), 4);
    let launcher = project.launcher_slots()[&slot].id();
    project.apply(set(launcher, Some(3_200))).unwrap();
    assert_eq!(required_reader(&project), 6);
    let saved = save_to_string(&project);
    assert_eq!(open_from_string(&saved).unwrap(), project);
    let mut downgrade: Value = serde_json::from_str(&saved).unwrap();
    downgrade["version"] = json!(4);
    downgrade["min_reader"] = json!(4);
    assert!(matches!(
        open_from_string(&downgrade.to_string()),
        Err(Error::InvariantViolation(InvariantViolation::MinReader))
    ));
    project.apply(set(launcher, None)).unwrap();
    assert_eq!(required_reader(&project), 4);
}
