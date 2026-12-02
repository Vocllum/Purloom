use crate::lifecycle_support;
use crate::studio_exec_support;

use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::lifecycle::{project_file, Choice, Generation};
use purloom_app::studio::{Request, Studio, StudioEvent, SuiteInsertTarget};
use purloom_app::Applied;
use purloom_core::{
    save_suite, Command, DeviceId, ModuleKind, Suite, SuiteInit, TrackId, SUITE_KIND,
};
use purloom_engine::factory_def;

use lifecycle_support::Temp;
use studio_exec_support::{project_in, Rig};

fn track(studio: &mut Studio) -> TrackId {
    let add = Command::AddTrack {
        name: "Keys".to_owned(),
    };
    TrackId(studio.commit(add).changes.created[0])
}

fn suite(studio: &mut Studio, track: TrackId) -> DeviceId {
    let add = Command::AddSuiteDevice {
        track,
        position: 0,
        kind: ModuleKind::new(SUITE_KIND).unwrap(),
        module_version: 1,
        params: Default::default(),
        inner: SuiteInit(Suite {
            name: "Rack".to_owned(),
            ..Suite::default()
        }),
    };
    DeviceId(studio.commit(add).changes.created[0])
}

fn file(temp: &Temp) -> PathBuf {
    let path = temp.join("synth.purloom-suite");
    let def = factory_def("purloom.basic-synth", 1).unwrap().unwrap();
    save_suite(&def, &path).unwrap();
    path
}

fn chain(track: TrackId) -> SuiteInsertTarget {
    SuiteInsertTarget::Track { track, position: 0 }
}

fn assert_insert_failed(
    events: &[StudioEvent],
    generation: Generation,
    target: SuiteInsertTarget,
    path: &Path,
    why: &str,
) {
    assert!(events.iter().any(|event| matches!(event,
        StudioEvent::SuiteInsertFinished { generation: g, path: p, target: t, result: Err(message) }
            if (*g, p.as_path(), *t) == (generation, path, target) && message.contains(why)
    )), "{events:?}");
}

#[test]
fn file_failures_leave_the_project_and_redo_stack_intact() {
    let temp = Temp::new("suite-file-errors");
    let folder = project_in(&temp, "song");
    let mut rig = Rig::open(&folder);
    let track_id = track(&mut rig.studio);
    let owner = suite(&mut rig.studio, track_id);
    track(&mut rig.studio);
    assert!(rig.studio.undo().changed);
    let generation = rig.studio.generation();
    let before = rig.studio.project().snapshot();
    let undo = rig.studio.history().undo_len();
    let redo = rig.studio.history().redo_len();
    assert_eq!(redo, 1);
    let edits = rig.studio.edits();
    let invalid = temp.join("damaged.purloom-suite");
    let absent = temp.join("missing.purloom-suite");
    let document = project_file(&folder);
    let original_bytes = fs::read(&document).unwrap();
    fs::write(&invalid, b"not JSON").unwrap();
    let target = chain(track_id);
    for path in [&invalid, &absent, &document] {
        assert_eq!(
            rig.studio.insert_suite(target, path.clone()),
            Applied::default()
        );
    }
    let missing_parent = temp.join("absent/suite.purloom-suite");
    for path in [&document, &missing_parent] {
        assert_eq!(
            rig.studio.save_suite(owner, path.clone()),
            Applied::default()
        );
    }
    assert_eq!(rig.studio.jobs().suite_files, 5);
    rig.wait(|studio| studio.jobs().suite_files == 0);
    let events = rig.studio.take_events();
    for (path, why) in [
        (&invalid, "JSON"),
        (&absent, "Cannot load"),
        (&document, "Purloom suite"),
    ] {
        assert_insert_failed(&events, generation, target, path, why);
    }
    for path in [&document, &missing_parent] {
        assert!(events.iter().any(|event| matches!(event,
            StudioEvent::SuiteSaveFinished { generation: g, path: p, source, result: Err(message) }
                if (*g, p, *source) == (generation, path, owner) && !message.is_empty()
        )), "{events:?}");
    }
    assert_eq!(fs::read(document).unwrap(), original_bytes);
    assert!(!missing_parent.exists());
    assert_eq!(rig.studio.project(), &before);
    assert_eq!(rig.studio.edits(), edits);
    assert_eq!(
        (
            rig.studio.history().undo_len(),
            rig.studio.history().redo_len()
        ),
        (undo, redo)
    );
    assert!(rig.studio.redo().changed);
}

#[test]
fn deleted_track_and_suite_targets_cannot_be_redirected() {
    let temp = Temp::new("suite-file-delete-target");
    let folder = project_in(&temp, "song");
    let mut rig = Rig::open(&folder);
    let removed = track(&mut rig.studio);
    let kept = track(&mut rig.studio);
    let owner = suite(&mut rig.studio, kept);
    let replacement = suite(&mut rig.studio, kept);
    let path = file(&temp);
    let generation = rig.studio.generation();
    let outer = chain(removed);
    let inner = SuiteInsertTarget::Suite { owner };
    assert_eq!(
        rig.studio.insert_suite(outer, path.clone()),
        Applied::default()
    );
    assert_eq!(
        rig.studio.insert_suite(inner, path.clone()),
        Applied::default()
    );
    assert!(rig.studio.remove_tracks(&[removed]).changed);
    assert!(
        rig.studio
            .commit(Command::RemoveDevice { id: owner })
            .changed
    );
    let before = rig.studio.project().snapshot();
    let edits = rig.studio.edits();
    let undo = rig.studio.history().undo_len();
    rig.wait(|studio| studio.jobs().suite_files == 0);
    let events = rig.studio.take_events();
    assert_insert_failed(&events, generation, outer, &path, "missing track");
    assert_insert_failed(&events, generation, inner, &path, "missing device");
    assert_eq!(rig.studio.project(), &before);
    assert_eq!(rig.studio.edits(), edits);
    assert_eq!(rig.studio.history().undo_len(), undo);
    assert_eq!(rig.studio.project().owner_track(replacement), Some(kept));
}

#[test]
fn an_insertion_follows_the_track_id_when_tracks_are_reordered() {
    let temp = Temp::new("suite-file-move-track");
    let folder = project_in(&temp, "song");
    let mut rig = Rig::open(&folder);
    let picked = track(&mut rig.studio);
    let other = track(&mut rig.studio);
    let existing = suite(&mut rig.studio, picked);
    let path = file(&temp);
    let generation = rig.studio.generation();
    let target = SuiteInsertTarget::Track {
        track: picked,
        position: 1,
    };
    assert_eq!(
        rig.studio.insert_suite(target, path.clone()),
        Applied::default()
    );
    assert!(
        rig.studio
            .commit(Command::MoveTrack {
                id: picked,
                position: 1
            })
            .changed
    );
    let id = DeviceId(rig.studio.project().next_id());
    rig.wait(|studio| studio.jobs().suite_files == 0);
    assert!(rig
        .studio
        .take_events()
        .contains(&StudioEvent::SuiteInsertFinished {
            generation,
            path,
            target,
            result: Ok(id),
        }));
    let tracks = rig.studio.project().tracks();
    assert_eq!(tracks[0].id, other);
    assert!(tracks[0].devices.is_empty());
    assert_eq!(tracks[1].id, picked);
    assert_eq!(
        (tracks[1].devices[0].id, tracks[1].devices[1].id),
        (existing, id)
    );
}

#[test]
fn a_new_project_cannot_receive_pending_loads_even_with_the_same_ids() {
    let temp = Temp::new("suite-file-stale-generation");
    let folder = project_in(&temp, "first");
    let path = file(&temp);
    let mut rig = Rig::open(&folder);
    let track_id = track(&mut rig.studio);
    let owner = suite(&mut rig.studio, track_id);
    let generation = rig.studio.generation();
    let targets = [chain(track_id), SuiteInsertTarget::Suite { owner }];
    for target in targets {
        assert_eq!(
            rig.studio.insert_suite(target, path.clone()),
            Applied::default()
        );
    }
    let folder = temp.join("second");
    assert_eq!(
        rig.studio.request(Request::New { folder }),
        Applied::default()
    );
    assert!(rig.studio.question().is_some());
    assert_eq!(rig.studio.answer(Choice::Discard), Applied::default());
    assert_ne!(rig.studio.generation(), generation);
    assert_eq!(track(&mut rig.studio), track_id);
    assert_eq!(suite(&mut rig.studio, track_id), owner);
    let fresh = rig.studio.project().snapshot();
    rig.wait(|studio| studio.jobs().suite_files == 0);
    let events = rig.studio.take_events();
    for target in targets {
        assert_insert_failed(&events, generation, target, &path, "project changed");
    }
    assert_eq!(rig.studio.project(), &fresh);
    assert_eq!(rig.studio.history().undo_len(), 2);
    assert_eq!(rig.studio.edits(), 2);
}

#[test]
fn pending_insertion_cannot_interrupt_opening_a_project() {
    let temp = Temp::new("suite-file-open-race");
    let first = project_in(&temp, "first");
    let second = project_in(&temp, "second");
    let path = file(&temp);
    let mut rig = Rig::open(&first);
    let track = track(&mut rig.studio);
    let target = chain(track);
    let generation = rig.studio.generation();
    assert_eq!(
        rig.studio.insert_suite(target, path.clone()),
        Applied::default()
    );
    assert_eq!(
        rig.studio.request(Request::Open {
            folder: second.clone()
        }),
        Applied::default()
    );
    assert_eq!(rig.studio.answer(Choice::Discard), Applied::default());
    rig.wait(|studio| !studio.jobs().opening && studio.jobs().suite_files == 0);
    let events = rig.studio.take_events();
    assert_insert_failed(&events, generation, target, &path, "being replaced");
    assert!(events.contains(&StudioEvent::Opened { folder: second }));
    assert_eq!(rig.studio.generation(), generation.next());
    assert!(rig.studio.project().tracks().is_empty());
    assert_eq!(rig.studio.history().undo_len(), 0);
}
