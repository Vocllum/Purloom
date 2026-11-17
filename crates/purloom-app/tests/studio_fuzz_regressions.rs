mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lifecycle_support::Temp;
use purloom_app::lifecycle::{create_project, project_file, Choice, Intent};
use purloom_app::studio::{NoticeKind, Question, Request, StudioEvent};
use purloom_app::{AppAction as A, Applied};
use purloom_core::{open_project, Command, Project, TrackId, TrackMix};
use purloom_ui::views::{ArrangementAction as Act, ControlPhase};
use studio_e2e_support::gestures::{ctx, NONE};
use studio_e2e_support::{same_modulo_ids, without_audio, Session};

fn opened(name: &str) -> (Session, Temp, PathBuf) {
    let temp = Temp::new(name);
    let folder = temp.join("song");
    create_project(&folder).unwrap();
    let session = Session::open(&folder, name, 44_100, None);
    (session, temp, folder)
}

fn saved(session: &mut Session) {
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert_eq!(without_audio(session.events()), [StudioEvent::Saved]);
    assert!(!session.studio.is_dirty());
}

fn on_disk(folder: &Path) -> Project {
    open_project(&project_file(folder)).unwrap().project
}

fn add_track(session: &mut Session, name: &str) {
    let name = name.to_owned();
    assert!(session.studio.commit(Command::AddTrack { name }).changed);
}

#[test]
fn an_undo_back_to_the_saved_position_while_a_save_runs_leaves_the_document_dirty() {
    let (mut session, _temp, folder) = opened("save-race-undo");
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the first save lands", |studio| !studio.jobs().saving);
    session.events();
    add_track(&mut session, "undone while it is written");
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    assert!(session.studio.undo().changed);
    assert_eq!(session.studio.project().tracks().len(), 0);
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert_eq!(on_disk(&folder).tracks().len(), 1);
    assert!(!same_modulo_ids(
        &on_disk(&folder),
        session.studio.project()
    ));
    assert!(
        session.studio.is_dirty(),
        "clean while the file holds the undone edit"
    );
    assert!(without_audio(session.events()).is_empty());
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the repair save lands", |studio| !studio.jobs().saving);
    assert_eq!(without_audio(session.events()), [StudioEvent::Saved]);
    assert!(!session.studio.is_dirty());
    assert!(same_modulo_ids(&on_disk(&folder), session.studio.project()));
}

#[test]
fn a_document_behind_its_file_asks_before_it_is_closed_or_replaced() {
    for then in [Intent::Close, Intent::New, Intent::Open] {
        let (mut session, temp, folder) = opened("ahead-asks");
        add_track(&mut session, "undone while it is written");
        assert_eq!(session.studio.request(Request::Save), Applied::default());
        assert!(session.studio.undo().changed);
        session.until("the save lands", |studio| !studio.jobs().saving);
        assert!(session.studio.is_dirty());
        let request = match then {
            Intent::Close => Request::Close,
            Intent::New => Request::New {
                folder: temp.join("fresh"),
            },
            Intent::Open => Request::Open { folder },
        };
        assert_eq!(session.studio.request(request), Applied::default());
        let asking = Some(Question::SaveChanges { then });
        assert_eq!(session.studio.question(), asking, "{then:?}");
        assert!(!session.poll().exit && session.studio.is_open(), "{then:?}");
        assert_eq!(session.studio.answer(Choice::Cancel), Applied::default());
        let stays = session.studio.question().is_none() && session.studio.is_dirty();
        assert!(stays, "{then:?}");
    }
}

#[test]
fn a_redo_back_to_the_saved_content_after_a_changed_save_stays_dirty_until_the_next_save() {
    let (mut session, _temp, folder) = opened("save-race-redo");
    add_track(&mut session, "kept");
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    assert!(session.studio.undo().changed);
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert!(session.studio.is_dirty());
    assert!(session.studio.redo().changed);
    assert!(session.studio.is_dirty());
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert!(!session.studio.is_dirty());
    assert!(same_modulo_ids(&on_disk(&folder), session.studio.project()));
}

#[test]
fn a_failed_save_after_an_undo_back_to_the_saved_position_leaves_the_document_clean() {
    let (mut session, _temp, folder) = opened("save-fails-after-undo");
    add_track(&mut session, "undone while the save fails");
    fs::remove_file(project_file(&folder)).unwrap();
    fs::create_dir(project_file(&folder)).unwrap();
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    assert!(session.studio.undo().changed);
    session.until("the failed save lands", |studio| !studio.jobs().saving);
    let events = without_audio(session.events());
    assert!(
        matches!(events.as_slice(), [StudioEvent::Notice { kind: NoticeKind::Warning, text }] if text.contains("project.purloom")),
        "{events:?}"
    );
    assert!(
        !session.studio.is_dirty(),
        "dirty after a save that wrote nothing"
    );
    assert_eq!(session.studio.project().tracks().len(), 0);
}

#[test]
fn a_gesture_cancelled_after_the_snapshot_of_a_save_leaves_the_document_dirty() {
    let (mut session, _temp, folder) = opened("save-race-cancel");
    add_track(&mut session, "mixed");
    saved(&mut session);
    let gain = |phase, gain| Act::SetGain {
        track: 0,
        gain,
        phase,
    };
    session.studio.apply(gain(ControlPhase::Begin, 1.0), ctx());
    assert!(
        session
            .studio
            .apply(gain(ControlPhase::Update, 0.25), ctx())
            .changed
    );
    assert_eq!(session.studio.request(Request::Save), Applied::default());
    session
        .studio
        .apply(gain(ControlPhase::Cancel, 0.25), ctx());
    assert_eq!(session.studio.project().tracks()[0].mix.gain, 1.0);
    session.until("the save lands", |studio| !studio.jobs().saving);
    assert_eq!(on_disk(&folder).tracks()[0].mix.gain, 0.25);
    assert!(
        session.studio.is_dirty(),
        "clean while the file holds the cancelled drag"
    );
    let again = session.studio.perform(A::SaveProject, ctx());
    assert_eq!(again, Applied::default());
    session.until("the repair save lands", |studio| !studio.jobs().saving);
    assert!(!session.studio.is_dirty());
    assert_eq!(on_disk(&folder).tracks()[0].mix.gain, 1.0);
}

fn with_a_control_group_open(name: &str) -> (Session, Temp, TrackId) {
    let (mut session, temp, _folder) = opened(name);
    add_track(&mut session, "mixed");
    let id = session.studio.project().tracks()[0].id;
    let begin = Act::SetGain {
        track: 0,
        gain: 1.0,
        phase: ControlPhase::Begin,
    };
    assert_eq!(session.studio.apply(begin, ctx()), Applied::default());
    (session, temp, id)
}

fn commit_into_the_group(session: &mut Session, id: TrackId) -> (u64, usize) {
    let counted = (session.studio.edits(), session.device().changes.get());
    let mix = TrackMix {
        gain: 0.5,
        ..TrackMix::default()
    };
    assert!(
        session
            .studio
            .commit(Command::SetTrackMix { id, mix })
            .changed
    );
    assert_eq!(session.studio.project().tracks()[0].mix, mix);
    counted
}

#[test]
fn escape_after_a_commit_into_the_control_group_reports_the_reverted_mix() {
    let (mut session, _temp, id) = with_a_control_group_open("group-escape");
    let counted = commit_into_the_group(&mut session, id);
    let applied = session.studio.perform(A::Escape, ctx());
    assert_eq!(
        session.studio.project().tracks()[0].mix,
        TrackMix::default()
    );
    assert!(
        applied.changed,
        "the cancel reverted the commit without saying so"
    );
    assert_eq!(session.studio.edits(), counted.0 + 2);
    assert_eq!(session.device().changes.get(), counted.1 + 2);
}

#[test]
fn a_click_after_a_commit_into_the_control_group_reports_the_reverted_mix() {
    let (mut session, _temp, id) = with_a_control_group_open("group-click");
    let counted = commit_into_the_group(&mut session, id);
    let click = Act::ClickEmpty {
        track: None,
        tick: 0.0,
        modifiers: NONE,
    };
    let applied = session.studio.apply(click, ctx());
    assert_eq!(
        session.studio.project().tracks()[0].mix,
        TrackMix::default()
    );
    assert!(
        applied.changed,
        "the cancel reverted the commit without saying so"
    );
    assert_eq!(session.studio.edits(), counted.0 + 2);
    assert_eq!(session.device().changes.get(), counted.1 + 2);
}

#[test]
fn the_start_of_another_control_and_the_cancel_phase_report_the_reverted_mix_too() {
    let gain = |track, phase| Act::SetGain {
        track,
        gain: 1.0,
        phase,
    };
    let pan = Act::SetPan {
        track: 0,
        pan: 0.0,
        phase: ControlPhase::Begin,
    };
    let ends = [
        ("a second begin", gain(0, ControlPhase::Begin)),
        ("a pan begin", pan),
        (
            "a begin on a row that is gone",
            gain(7, ControlPhase::Begin),
        ),
        ("the cancel phase", gain(0, ControlPhase::Cancel)),
    ];
    for (what, end) in ends {
        let (mut session, _temp, id) = with_a_control_group_open("group-end");
        let counted = commit_into_the_group(&mut session, id);
        let applied = session.studio.apply(end, ctx());
        let mix = session.studio.project().tracks()[0].mix;
        assert_eq!(mix, TrackMix::default(), "{what}");
        assert!(applied.changed, "{what}: the revert was not reported");
        assert_eq!(session.studio.edits(), counted.0 + 2, "{what}");
        assert_eq!(session.device().changes.get(), counted.1 + 2, "{what}");
    }
}

#[test]
fn a_replaced_device_is_not_kept_alive_by_the_session() {
    let temp = Temp::new("device-dropped");
    let mut session = Session::new("device-dropped", 44_100);
    let new = |name: &str| Request::New {
        folder: temp.join(name),
    };
    assert_eq!(session.studio.request(new("one")), Applied::default());
    let first = Rc::downgrade(&session.device().live);
    assert_eq!(session.studio.request(new("two")), Applied::default());
    assert!(first.upgrade().is_none(), "the first device is still alive");
}

#[test]
fn a_refused_commit_into_the_control_group_leaves_the_group_unedited() {
    let (mut session, _temp, id) = with_a_control_group_open("group-refused");
    let counted = (session.studio.edits(), session.device().changes.get());
    let mix = TrackMix {
        gain: 9.0,
        ..TrackMix::default()
    };
    let refused = session.studio.commit(Command::SetTrackMix { id, mix });
    assert!(!refused.changed && refused.message.is_some());
    let escaped = session.studio.perform(A::Escape, ctx());
    assert!(!escaped.changed, "the cancel reported a change nobody made");
    let after = (session.studio.edits(), session.device().changes.get());
    assert_eq!(after, counted);
}
