mod common;
#[path = "common/open.rs"]
mod open;

use open::open_from_string;
use purloom_core::{
    required_reader, save_to_string, validate_project, ClipCopyMode, ClipId, ClipMixProps, Command,
    Error, History, InvariantViolation, LaneId, LauncherSlot, Project, Tick, TrackId,
};
use serde_json::{json, Value};

fn mix() -> ClipMixProps {
    ClipMixProps {
        fade_in_ticks: Tick(24),
        fade_out_ticks: Tick(30),
        gain_db: -7.,
        ..ClipMixProps::default()
    }
}

fn fixture() -> (Project, TrackId, ClipId, ClipId) {
    let mut project = Project::new();
    let track = project.add_track("Audio and notes").unwrap();
    let asset = project
        .add_asset("audio/probe.wav", "a".repeat(64), 2, 48_000, 48_000)
        .unwrap();
    let audio = project.add_clip(track, asset, Tick(0), 0, 48_000).unwrap();
    let note = ClipId(project.next_id());
    project
        .apply(Command::AddNoteClip {
            track,
            start: Tick(0),
            length: Tick(960),
        })
        .unwrap();
    project.set_clip_mix_props(audio, Some(mix())).unwrap();
    (project, track, audio, note)
}

fn encode(project: &Project) -> Value {
    serde_json::from_str(&save_to_string(project)).unwrap()
}

fn load(file: &Value) -> purloom_core::Result<Project> {
    open_from_string(&file.to_string())
}

fn muted_file(project: &Project) -> Value {
    let mut file = encode(project);
    (file["version"], file["min_reader"]) = (json!(13), json!(13));
    file["production"]["clip_mix"][0]["muted"] = json!(true);
    file
}

#[test]
fn legacy_clip_mix_keeps_its_bytes_and_only_active_mute_requires_reader_thirteen() {
    let (legacy, _, audio, _) = fixture();
    let old_bytes = save_to_string(&legacy);
    let mut explicit_unmuted = encode(&legacy);
    assert_eq!(explicit_unmuted["min_reader"], json!(10));
    assert!(!old_bytes.contains("\"muted\""));
    assert_eq!(
        save_to_string(&open_from_string(&old_bytes).unwrap()),
        old_bytes
    );
    explicit_unmuted["production"]["clip_mix"][0]["muted"] = json!(false);
    assert_eq!(save_to_string(&load(&explicit_unmuted).unwrap()), old_bytes);

    let mut file = muted_file(&legacy);
    file["version"] = json!(14);
    file["production"]["clip_mix"][0]["future_key"] = json!({"accent":"violet"});
    let loaded = load(&file).unwrap();
    assert_eq!(required_reader(&loaded), 13);
    let saved = encode(&loaded);
    assert_eq!(saved["version"], json!(13));
    assert_eq!(saved["min_reader"], json!(13));
    assert_eq!(saved["production"]["clip_mix"][0]["muted"], json!(true));
    assert!(saved["production"]["clip_mix"][0]
        .get("future_key")
        .is_none());
    assert_eq!(loaded.clip_mix_props(audio).unwrap().gain_db, -7.);
    assert_eq!(load(&saved).unwrap(), loaded);
}

#[test]
fn mute_with_a_lying_reader_or_ambiguous_value_is_refused_even_when_pruning() {
    let (project, _, _, _) = fixture();
    let mut file = muted_file(&project);
    for (version, reader) in [(10, 10), (12, 12), (13, 11), (14, 12)] {
        (file["version"], file["min_reader"]) = (json!(version), json!(reader));
        assert!(matches!(
            load(&file),
            Err(Error::InvariantViolation(InvariantViolation::MinReader))
        ));
        file["production"]["clip_mix"][0]["future_key"] = json!(0);
        assert!(matches!(
            load(&file),
            Err(Error::InvariantViolation(InvariantViolation::MinReader))
        ));
        file["production"]["clip_mix"][0]
            .as_object_mut()
            .unwrap()
            .remove("future_key");
    }

    let mut file = muted_file(&project);
    file["production"]["clip_mix"][0]["muted"] = Value::Null;
    assert!(matches!(load(&file), Err(Error::InvalidJson(_))));
    file["production"]["clip_mix"][0]["muted"] = json!(true);
    let duplicate = file
        .to_string()
        .replace("\"muted\":true", "\"muted\":true,\"muted\":false");
    assert!(matches!(
        open_from_string(&duplicate),
        Err(Error::InvalidJson(_))
    ));
}

#[test]
fn history_replays_mute_without_replacing_mix_and_restores_it_after_deletion() {
    let (mut project, _, audio, _) = fixture();
    let imported = load(&muted_file(&project)).unwrap();
    let muted = *imported.clip_mix_props(audio).unwrap();
    let mut history = History::new();
    let command = |props| Command::SetClipMixProps {
        clip: audio,
        props: Some(props),
    };
    assert_ne!(muted, mix());
    assert!(!muted.is_default());
    assert_eq!(muted.sanitized(), muted);
    assert_eq!(muted.gain_db, mix().gain_db);
    assert_eq!(muted.fade_in_ticks, mix().fade_in_ticks);
    assert_eq!(muted.fade_out_ticks, mix().fade_out_ticks);
    history.do_(&mut project, command(muted)).unwrap();
    assert_eq!(required_reader(&project), 13);
    history.do_(&mut project, command(mix())).unwrap();
    assert_eq!(required_reader(&project), 10);
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.clip_mix_props(audio), Some(&muted));
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.clip_mix_props(audio), Some(&mix()));
    assert!(history.undo(&mut project).unwrap());
    history
        .do_(&mut project, Command::RemoveClip { id: audio })
        .unwrap();
    assert_eq!(project.clip_mix_props(audio), None);
    assert_eq!(required_reader(&project), 2);
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.clip_mix_props(audio), Some(&muted));
    validate_project(&project).unwrap();
}

#[test]
fn arranged_or_launcher_notes_cannot_gain_an_audio_mute_via_edit_file_or_snapshot() {
    let (project, track, audio, note) = fixture();
    let mut project = load(&muted_file(&project)).unwrap();
    let muted = *project.clip_mix_props(audio).unwrap();
    let slot = LauncherSlot { track, scene: 2 };
    project
        .apply(Command::CopyToLauncher { clip: note, slot })
        .unwrap();
    let launcher_note = project.launcher_slots()[&slot].id();
    for midi in [note, launcher_note] {
        project.set_clip_mix_props(midi, Some(mix())).unwrap();
        let unchanged = project.snapshot();
        for result in [
            project.set_clip_mix_props(midi, Some(muted)).map(drop),
            project
                .apply(Command::SetClipMixProps {
                    clip: midi,
                    props: Some(muted),
                })
                .map(drop),
        ] {
            assert!(matches!(
                result,
                Err(Error::InvariantViolation(InvariantViolation::ClipMixProps))
            ));
        }
        let mut snapshot = project.production_snapshot();
        snapshot.clip_mix.insert(midi, muted);
        assert!(matches!(
            project.restore_production_snapshot(snapshot),
            Err(Error::InvariantViolation(InvariantViolation::ClipMixProps))
        ));
        assert_eq!(project, unchanged);

        let mut file = encode(&project);
        let entry = file["production"]["clip_mix"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry["clip"] == json!(midi.0))
            .unwrap();
        entry["muted"] = json!(true);
        assert!(matches!(
            load(&file),
            Err(Error::InvariantViolation(InvariantViolation::ClipMixProps))
        ));
        assert_eq!(load(&encode(&project)).unwrap(), project);
    }
}

#[test]
fn linked_audio_and_take_sources_keep_independent_mute_through_launcher_replace_clear_and_undo() {
    let (project, track, audio, _) = fixture();
    let mut project = load(&muted_file(&project)).unwrap();
    let muted = *project.clip_mix_props(audio).unwrap();
    let lane = LaneId(project.next_id());
    project
        .apply(Command::AddTakeLane {
            track,
            name: "Take".into(),
        })
        .unwrap();
    project
        .apply(Command::SetTakeLaneSourceClip {
            id: lane,
            source_clip: Some(audio),
        })
        .unwrap();

    let mut history = History::new();
    let linked = ClipId(
        history
            .do_changes(
                &mut project,
                Command::DuplicateClipLinked {
                    id: audio,
                    track,
                    start: Tick(3840),
                },
            )
            .unwrap()
            .created[0],
    );
    assert_eq!(project.clip_mix_props(linked), Some(&muted));

    let slot = LauncherSlot { track, scene: 0 };
    history
        .do_(
            &mut project,
            Command::CopyToLauncherMode {
                clip: audio,
                slot,
                mode: ClipCopyMode::Link,
            },
        )
        .unwrap();
    let launched = project.launcher_slots()[&slot].id();
    assert_eq!(project.clip_mix_props(launched), Some(&muted));
    assert_eq!(project.share_mode(audio), project.share_mode(launched));
    let copy = ClipId(
        history
            .do_changes(
                &mut project,
                Command::CopyToArranger {
                    slot,
                    track,
                    start: Tick(7680),
                },
            )
            .unwrap()
            .created[0],
    );
    assert_eq!(project.clip_mix_props(copy), Some(&muted));

    history
        .do_(
            &mut project,
            Command::SetClipMixProps {
                clip: linked,
                props: Some(mix()),
            },
        )
        .unwrap();
    assert_eq!(project.clip_mix_props(audio), Some(&muted));
    assert_eq!(project.clip_mix_props(launched), Some(&muted));
    assert_eq!(load(&encode(&project)).unwrap(), project);

    for removal in [
        Command::CopyToLauncher { clip: linked, slot },
        Command::ClearLauncherSlot { slot },
    ] {
        history.do_(&mut project, removal).unwrap();
        assert_eq!(project.clip_mix_props(launched), None);
        validate_project(&project).unwrap();
        assert!(history.undo(&mut project).unwrap());
        assert_eq!(project.launcher_slots()[&slot].id(), launched);
        assert_eq!(project.clip_mix_props(launched), Some(&muted));
        assert_eq!(project.take_lanes()[&lane].source_clip, Some(audio));
    }
}

#[test]
fn a_stretched_split_keeps_mute_and_divides_fades_across_the_cut() {
    let (project, _, audio, _) = fixture();
    let mut project = load(&muted_file(&project)).unwrap();
    let original = ClipMixProps {
        fade_in_ticks: Tick(1200),
        fade_out_ticks: Tick(1440),
        ..*project.clip_mix_props(audio).unwrap()
    };
    project.set_clip_mix_props(audio, Some(original)).unwrap();
    project
        .apply(Command::SetClipStretch {
            id: audio,
            length: Some(Tick(1920)),
        })
        .unwrap();
    let mut history = History::new();
    let right = ClipId(
        history
            .do_changes(
                &mut project,
                Command::SplitStretchedClip {
                    id: audio,
                    at: Tick(960),
                },
            )
            .unwrap()
            .created[0],
    );
    let expected_left = ClipMixProps {
        fade_in_ticks: Tick(960),
        fade_out_ticks: Tick(480),
        ..original
    };
    let expected_right = ClipMixProps {
        fade_in_ticks: Tick(240),
        fade_out_ticks: Tick(960),
        ..original
    };
    assert_eq!(project.clip_mix_props(audio), Some(&expected_left));
    assert_eq!(project.clip_mix_props(right), Some(&expected_right));
    assert_eq!(required_reader(&project), 13);
    assert!(history.undo(&mut project).unwrap());
    assert_eq!(project.clip_mix_props(audio), Some(&original));
    assert_eq!(project.clip_mix_props(right), None);
    assert!(history.redo(&mut project).unwrap());
    assert_eq!(project.clip_mix_props(right), Some(&expected_right));

    validate_project(&project).unwrap();
}

#[test]
fn fade_only_split_removes_the_default_half_even_when_the_caller_omits_it() {
    for (head, app_tail) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut project, _, audio, _) = fixture();
        let fade = ClipMixProps {
            fade_in_ticks: Tick(if head { 40 } else { 0 }),
            fade_out_ticks: Tick(if head { 0 } else { 40 }),
            ..ClipMixProps::default()
        };
        project.set_clip_mix_props(audio, Some(fade)).unwrap();
        project
            .apply(Command::SetClipStretch {
                id: audio,
                length: Some(Tick(1920)),
            })
            .unwrap();
        let right = ClipId(project.next_id());
        let split = Command::SplitStretchedClip {
            id: audio,
            at: Tick(960),
        };
        let expected_left = head.then_some(fade);
        let expected_right = (!head).then_some(fade);
        let command = if app_tail {
            let mut edits = vec![split];
            if expected_left != Some(fade) {
                edits.push(Command::SetClipMixProps {
                    clip: audio,
                    props: expected_left,
                });
            }
            if expected_right.is_some() {
                edits.push(Command::SetClipMixProps {
                    clip: right,
                    props: expected_right,
                });
            }
            Command::Batch(edits)
        } else {
            split
        };
        let mut history = History::new();
        let changes = history.do_changes(&mut project, command).unwrap();
        assert_eq!(changes.created, vec![right.0]);
        assert_eq!(project.clip_mix_props(audio).copied(), expected_left);
        assert_eq!(project.clip_mix_props(right).copied(), expected_right);
        assert_eq!(history.undo_len(), 1);
        assert!(history.undo(&mut project).unwrap());
        assert_eq!(project.clip_mix_props(audio), Some(&fade));
        assert_eq!(project.clip_mix_props(right), None);
        assert!(history.redo(&mut project).unwrap());
        assert_eq!(project.clip_mix_props(audio).copied(), expected_left);
        assert_eq!(project.clip_mix_props(right).copied(), expected_right);
    }
}
