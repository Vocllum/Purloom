use crate::lifecycle_support;
use crate::studio_exec_support;

use std::fs;
use std::path::PathBuf;

use lifecycle_support::{expected_new_project, Temp};
use purloom_app::lifecycle::{create_project, project_file, Choice, Intent};
use purloom_app::studio::{FolderUse, Jobs, Need, Question, Request, Studio, StudioEvent};
use purloom_app::{AppAction as A, Applied, PyramidState};
use purloom_core::{open_project, AssetStatus, Command, Tick};
use studio_exec_support::{ctx, notices, on_disk, shape, sources, Rig, NO_PROJECT};

fn add_track(rig: &mut Rig, name: &str) {
    let name = name.to_owned();
    assert!(rig.studio.commit(Command::AddTrack { name }).changed);
}

#[test]
fn a_project_is_created_filled_saved_and_reopened_without_a_window() {
    let (temp, mut rig) = (Temp::new("end"), Rig::empty());
    let folder = temp.join("song");
    let created = rig.studio.request(Request::New {
        folder: folder.clone(),
    });
    assert_eq!(created, Applied::default());
    assert!(rig.studio.is_open() && !rig.studio.is_dirty());
    assert_eq!(rig.studio.folder(), Some(folder.as_path()));
    assert_eq!(on_disk(&folder), expected_new_project());
    let opened = StudioEvent::Opened {
        folder: folder.clone(),
    };
    assert_eq!(rig.studio.take_events(), [opened]);

    let empty = rig.studio.project().snapshot();
    rig.studio.set_play_start(1_920.0);
    let files = sources(&temp.join("in"));
    rig.studio.request(Request::Import { files });
    assert!(rig.studio.wants_frame());
    assert_eq!(rig.studio.jobs().importing, 1);
    rig.idle();
    assert!(!rig.studio.wants_frame() && rig.studio.jobs() == Jobs::default());
    let finished = StudioEvent::ImportFinished {
        added: 3,
        skipped: 0,
    };
    assert_eq!(rig.studio.take_events(), [finished]);

    let project = rig.studio.project();
    let assets: Vec<_> = project.assets().values().collect();
    let facts: Vec<_> = assets.iter().map(|a| (a.sample_rate, a.frames)).collect();
    assert_eq!(
        facts,
        [(44_100, 352_800), (48_000, 384_000), (96_000, 768_000)]
    );
    let names: Vec<_> = project.tracks().iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(project.clips().len(), 3);
    for clip in project.clips().values() {
        let end = project.clip_end(clip.id).unwrap();
        assert!(clip.start == Tick(1_920) && (end.0 - 17_280).abs() <= 1);
    }
    for asset in assets {
        let state = rig.studio.waveform_state(asset.id);
        let ready = |p: &PyramidState| matches!(p, PyramidState::Ready(w) if w.frames() == asset.frames as u64);
        assert!(state.is_some_and(ready));
        assert_eq!(rig.studio.statuses()[&asset.id], AssetStatus::Ok);
    }

    assert_eq!(rig.studio.history().undo_len(), 1);
    rig.studio.undo();
    let undone = rig.studio.project();
    assert_eq!(shape(undone), shape(&empty));
    rig.studio.redo();
    assert_eq!(rig.studio.project().clips().len(), 3);

    assert!(rig.studio.is_dirty());
    rig.studio.request(Request::Save);
    assert!(rig.studio.jobs().saving);
    rig.idle();
    assert!(!rig.studio.is_dirty() && !rig.studio.jobs().saving);
    assert_eq!(rig.studio.take_events(), [StudioEvent::Saved]);
    let reopened = open_project(&project_file(&folder)).unwrap();
    assert_eq!(&reopened.project, rig.studio.project());
    assert!(reopened
        .asset_statuses
        .values()
        .all(|status| *status == AssetStatus::Ok));
    add_track(&mut rig, "late");
    assert!(rig.studio.is_dirty());
}

fn session(temp: &Temp, dirty: bool) -> (Rig, [Request; 3], PathBuf) {
    let (home, other) = (temp.join("home"), temp.join("other"));
    create_project(&home).unwrap();
    create_project(&other).unwrap();
    let mut rig = Rig::open(&home);
    rig.studio.set_play_start(960.0);
    if dirty {
        add_track(&mut rig, "x");
    }
    let fresh = Request::New {
        folder: temp.join("fresh"),
    };
    let requests = [fresh, Request::Open { folder: other }, Request::Close];
    (rig, requests, home)
}

fn moved(rig: &mut Rig, request: &Request) -> bool {
    rig.idle();
    let exit = rig.studio.poll(0.0).exit;
    match request {
        Request::New { folder } | Request::Open { folder } => {
            rig.studio.folder() == Some(folder.as_path())
        }
        _ => exit,
    }
}

#[test]
fn new_open_and_close_ask_only_for_a_dirty_project_and_obey_the_three_answers() {
    let intents = [Intent::New, Intent::Open, Intent::Close];
    for index in 0..3 {
        let temp = Temp::new("clean");
        let (mut rig, requests, _) = session(&temp, false);
        let applied = rig.studio.request(requests[index].clone());
        assert_eq!(applied, Applied::default());
        assert!(rig.studio.question().is_none() && !rig.studio.jobs().asking);
        assert!(moved(&mut rig, &requests[index]));
        let start = rig.studio.editor().play_start();
        assert_eq!(start, Tick(if index < 2 { 0 } else { 960 }));
        let events = rig.studio.take_events();
        match &requests[index] {
            Request::New { folder } | Request::Open { folder } => {
                let opened = StudioEvent::Opened {
                    folder: folder.clone(),
                };
                assert_eq!(events, [opened]);
            }
            _ => assert!(events.is_empty()),
        }
        for (choice, saves, goes) in [
            (Choice::Cancel, false, false),
            (Choice::Discard, false, true),
            (Choice::Save, true, true),
        ] {
            let temp = Temp::new("dirty");
            let (mut rig, requests, home) = session(&temp, true);
            rig.studio.request(requests[index].clone());
            let asking = Some(Question::SaveChanges {
                then: intents[index],
            });
            assert_eq!(rig.studio.question(), asking);
            assert!(rig.studio.jobs().asking && rig.studio.folder() == Some(home.as_path()));
            assert!(!rig.studio.poll(0.0).exit);
            rig.studio.answer(choice);
            assert_eq!(
                moved(&mut rig, &requests[index]),
                goes,
                "{index} {choice:?}"
            );
            assert_eq!(on_disk(&home).tracks().len(), usize::from(saves));
            assert!(rig.studio.question().is_none() && !rig.studio.jobs().asking);
            assert_eq!(rig.studio.is_dirty(), !goes, "{index} {choice:?}");
            let start = rig.studio.editor().play_start();
            assert_eq!(start, Tick(if goes && index < 2 { 0 } else { 960 }));
        }
    }
}

#[test]
fn a_failed_save_answer_keeps_the_project_open_and_dirty_and_the_next_request_works() {
    let temp = Temp::new("failed");
    let (mut rig, _, home) = session(&temp, true);
    fs::remove_dir_all(&home).unwrap();
    rig.studio.request(Request::Close);
    rig.studio.answer(Choice::Save);
    rig.idle();
    let events = rig.studio.take_events();
    let text = notices(&events);
    assert_eq!(text.len(), 1);
    assert!(text[0].starts_with("cannot save \"home\": the project folder is missing"));
    assert!(rig.studio.is_open() && rig.studio.is_dirty() && rig.studio.question().is_none());
    assert!(!rig.studio.poll(0.0).exit);
    fs::create_dir(&home).unwrap();
    rig.studio.request(Request::Save);
    rig.idle();
    assert!(!rig.studio.is_dirty());
    assert_eq!(on_disk(&home).tracks().len(), 1);
}

#[test]
fn actions_name_what_they_need_and_the_frontend_answers_with_a_request() {
    let wants = [
        (A::NewProject, Need::Folder(FolderUse::New)),
        (A::OpenProject, Need::Folder(FolderUse::Open)),
        (A::ImportAudio, Need::AudioFiles),
        (A::ExportAudio, Need::ExportTarget),
    ];
    for (action, need) in wants {
        assert_eq!(Studio::needs(action), Some(need));
    }
    assert_eq!(Studio::needs(A::SaveProject), None);
    assert_eq!(Studio::needs(A::Undo), None);

    let mut rig = Rig::empty();
    let refused = Applied {
        message: Some(NO_PROJECT.to_owned()),
        ..Applied::default()
    };
    for action in [A::SaveProject, A::ImportAudio, A::ExportAudio] {
        assert!(!rig.studio.can(action));
        assert_eq!(rig.studio.perform(action, ctx()), refused, "{action:?}");
    }
    let (new, open) = (A::NewProject, A::OpenProject);
    assert!(rig.studio.can(new) && rig.studio.can(open));
    assert_eq!(rig.studio.perform(new, ctx()).deferred, Some(new));
    let events = rig.studio.take_events();
    assert_eq!(notices(&events), [NO_PROJECT]);
    let files = vec![PathBuf::from("x.wav")];
    let refused = rig.studio.request(Request::Import { files });
    assert_eq!(refused.message.as_deref(), Some(NO_PROJECT));

    let temp = Temp::new("actions");
    let (mut rig, _, _) = session(&temp, false);
    let deferred = |action| Applied {
        deferred: Some(action),
        ..Applied::default()
    };
    for action in [
        A::NewProject,
        A::OpenProject,
        A::ImportAudio,
        A::ExportAudio,
    ] {
        assert!(rig.studio.can(action));
        assert_eq!(rig.studio.perform(action, ctx()), deferred(action));
    }
    assert!(rig.studio.can(A::SaveProject));
    assert_eq!(
        rig.studio.perform(A::SaveProject, ctx()),
        Applied::default()
    );
    assert!(rig.studio.jobs().saving);
    let busy = rig.studio.perform(A::SaveProject, ctx()).message;
    assert_eq!(busy.as_deref(), Some("the project is already being saved"));
    rig.idle();
    assert_eq!(rig.studio.take_events().last(), Some(&StudioEvent::Saved));
}
