use std::convert::Infallible;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use purloom_app::lifecycle::{create_project, Choice};
use purloom_app::studio::{
    recovery_dir_for, RecoveryProbe, Request, Services, Studio, RECOVERY_DIR_NAME,
    RECOVERY_JOURNAL_FILE,
};
use purloom_app::v2_app::V2SettingsRuntime;
use purloom_app::{QueuedV2Dialogs, V2Controller, V2HeadlessApp};
use purloom_audio_io::{AssetStore, DEFAULT_BUDGET_BYTES};
use purloom_core::{hash_file, ClipId, Command, NewNote, Project, Tick, TrackId, TrackMix, PPQ};
use purloom_engine::{
    compile_with_project_fades, prepare_assets, render_blocks, EngineConfig, ModuleRegistry,
};
use purloom_features::dialogs_settings::{ID_RECOVERY_DISCARD, ID_RECOVERY_RECOVER};
use purloom_features::V2Action;
use purloom_ui_core::{InputEvent, Modifiers, PointerButton, WidgetId};

const WAIT: Duration = Duration::from_secs(5);
const SETTLE: Duration = Duration::from_millis(200);
const RATE: u32 = 48_000;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "purloom-crash-recovery-{label}-{}-{}",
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

fn project_folder(dir: &TempDir, name: &str) -> PathBuf {
    let folder = dir.0.join(name);
    create_project(&folder).unwrap();
    folder
}

fn folder_with_dirty_journal(dir: &TempDir, name: &str) -> PathBuf {
    let folder = project_folder(dir, name);
    let mut project = Project::new();
    project.add_track("Recovered Pad").unwrap();
    Studio::write_recovery_checkpoint_to(&folder, &project, 7).unwrap();
    folder
}

fn runtime(autosave: bool, recovery: bool) -> V2SettingsRuntime {
    let mut runtime = V2SettingsRuntime::in_memory();
    runtime.profile.autosave_enabled = autosave;
    runtime.profile.auto_recovery_enabled = recovery;
    runtime.profile.autosave_interval_secs = 60;
    runtime
}

fn controller(folder: &Path, autosave: bool) -> V2Controller {
    let studio = Studio::open_folder(folder, Services::headless()).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(autosave, true));
    ctrl
}

fn pump_until(
    ctrl: &mut V2Controller,
    now_s: f64,
    mut done: impl FnMut(&V2Controller) -> bool,
) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        ctrl.poll_and_sync(now_s);
        if done(ctrl) {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

fn pump_for(ctrl: &mut V2Controller, now_s: f64, span: Duration) {
    let deadline = Instant::now() + span;
    while Instant::now() < deadline {
        ctrl.poll_and_sync(now_s);
        thread::sleep(Duration::from_millis(5));
    }
}

fn app_until(app: &mut V2HeadlessApp, mut done: impl FnMut(&V2HeadlessApp) -> bool) -> bool {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        app.poll_and_sync(0.0);
        if done(app) {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

fn checkpoint_revision(ctrl: &V2Controller, folder: &Path) -> Option<u64> {
    match ctrl.probe_crash_recovery(folder) {
        RecoveryProbe::Available(info) => Some(info.revision),
        _ => None,
    }
}

fn add_track(ctrl: &mut V2Controller, name: &str) {
    let applied = ctrl.studio_mut().commit(Command::AddTrack {
        name: name.to_owned(),
    });
    assert!(applied.changed);
}

fn has_track(studio: &Studio, name: &str) -> bool {
    studio
        .project()
        .tracks()
        .iter()
        .any(|track| track.name == name)
}

fn failures(ctrl: &V2Controller) -> usize {
    ctrl.notices()
        .iter()
        .filter(|text| text.contains("恢复检查点失败"))
        .count()
}

#[test]
fn autosave_runs_in_the_live_loop() {
    let dir = TempDir::new("live-loop");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| checkpoint_revision(ctrl, &folder)
            .is_some()),
        "poll_and_sync alone never wrote a recovery checkpoint"
    );
    let journal =
        fs::read_to_string(recovery_dir_for(&folder).join(RECOVERY_JOURNAL_FILE)).unwrap();
    assert!(journal.contains("\"dirty\""), "{journal}");
}

#[test]
fn autosave_respects_the_interval() {
    let dir = TempDir::new("interval");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));
    let first = checkpoint_revision(&ctrl, &folder).unwrap();

    add_track(&mut ctrl, "Bass");
    pump_for(&mut ctrl, 30.0, SETTLE);
    assert_eq!(
        checkpoint_revision(&ctrl, &folder),
        Some(first),
        "a checkpoint was written before the 60 s interval ran out"
    );
    assert!(
        pump_until(&mut ctrl, 61.0, |ctrl| {
            checkpoint_revision(ctrl, &folder).is_some_and(|revision| revision > first)
        }),
        "no newer checkpoint after the interval"
    );
}

fn checkpoint_during_held_v2_automation(manual: bool) {
    use purloom_core::Target;
    use purloom_features::ControlPhase;

    let dir = TempDir::new("held-v2-automation");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    pump_for(&mut ctrl, 0.0, SETTLE);
    add_track(&mut ctrl, "Automation");
    let track = ctrl
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|track| track.name == "Automation")
        .unwrap()
        .id;
    let target = Target::Gain(track);
    let before = ctrl.write_recovery_checkpoint_now().unwrap();
    let before_journal = fs::read(&before.journal_path).unwrap();
    let history = ctrl.studio().history().undo_len();
    let point = |phase, tick, value| V2Action::SetTrackAutoPoint {
        track_id: track.0,
        tick,
        value,
        phase,
    };
    let points = |project: &Project| {
        project
            .lanes_of_target(&target)
            .flat_map(|lane| lane.points())
            .map(|point| (point.tick, point.value))
            .collect::<Vec<_>>()
    };
    assert!(points(ctrl.studio().project()).is_empty());

    ctrl.dispatch_actions(&[
        point(ControlPhase::Begin, 120.0, 0.25),
        point(ControlPhase::Update, 240.0, 0.75),
    ]);
    let held = [(Tick(120), 0.25), (Tick(240), 0.75)];
    assert_eq!(points(ctrl.studio().project()), held);
    assert!(!ctrl.studio().editor().busy());
    assert!(ctrl.studio().is_dirty());
    assert_eq!(ctrl.studio().history().undo_len(), history + 1);
    if manual {
        assert!(ctrl.write_recovery_checkpoint_now().is_err());
    } else {
        assert!(!ctrl.studio_mut().checkpoint_if_due(61.0, 60.0));
        assert!(ctrl.studio_mut().checkpoint_wake_at(60.0).is_none());
    }
    pump_for(&mut ctrl, 61.0, SETTLE);
    assert_eq!(Studio::probe_recovery_points(&folder), [before.clone()]);
    assert_eq!(fs::read(&before.journal_path).unwrap(), before_journal);

    ctrl.dispatch_actions(&[point(ControlPhase::End, 240.0, 0.75)]);
    assert_eq!(ctrl.studio().history().undo_len(), history + 1);
    let committed = ctrl.studio().revision();
    assert!(pump_until(&mut ctrl, 61.0, |ctrl| {
        checkpoint_revision(ctrl, &folder) == Some(committed)
    }));
    let after = Studio::probe_recovery_points(&folder).pop().unwrap();
    assert!(after.revision > before.revision);
    let recovered = Studio::recover_from_journal_at(&after.journal_path).unwrap();
    assert_eq!(points(&recovered.project), held);
}

#[test]
fn automatic_checkpoint_waits_for_a_v2_automation_group_to_finish() {
    checkpoint_during_held_v2_automation(false);
}

#[test]
fn manual_checkpoint_cannot_publish_a_held_v2_automation_group() {
    checkpoint_during_held_v2_automation(true);
}

#[test]
fn an_unchanged_project_is_not_checkpointed_twice() {
    let dir = TempDir::new("unchanged");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));
    let journal = recovery_dir_for(&folder).join(RECOVERY_JOURNAL_FILE);
    let written = fs::read(&journal).unwrap();

    pump_for(&mut ctrl, 61.0, SETTLE);
    pump_for(&mut ctrl, 200.0, SETTLE);
    assert_eq!(fs::read(&journal).unwrap(), written);
}

#[test]
fn a_clean_or_disabled_project_writes_no_checkpoint() {
    let dir = TempDir::new("quiet");
    let folder = project_folder(&dir, "song");

    let mut clean = controller(&folder, true);
    pump_for(&mut clean, 61.0, SETTLE);
    assert_eq!(clean.probe_crash_recovery(&folder), RecoveryProbe::None);
    drop(clean);

    let mut off = controller(&folder, false);
    add_track(&mut off, "Pad");
    pump_for(&mut off, 61.0, SETTLE);
    assert_eq!(off.probe_crash_recovery(&folder), RecoveryProbe::None);

    off.set_settings_runtime(runtime(true, false));
    pump_for(&mut off, 200.0, SETTLE);
    assert_eq!(off.probe_crash_recovery(&folder), RecoveryProbe::None);
}

#[test]
fn saving_clears_the_checkpoint_and_stops_the_writes() {
    let dir = TempDir::new("saved");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));

    ctrl.dispatch_actions(&[V2Action::Save]);
    assert!(
        pump_until(&mut ctrl, 1.0, |ctrl| {
            ctrl.probe_crash_recovery(&folder) == RecoveryProbe::None
        }),
        "saving left the recovery journal behind"
    );
    pump_for(&mut ctrl, 200.0, SETTLE);
    assert_eq!(ctrl.probe_crash_recovery(&folder), RecoveryProbe::None);
}

#[test]
fn a_dirty_journal_is_offered_when_a_project_is_opened() {
    let dir = TempDir::new("offer-open");
    let current = project_folder(&dir, "current");
    let crashed = folder_with_dirty_journal(&dir, "crashed");
    let mut app = V2HeadlessApp::open_folder(&current, Services::headless()).unwrap();
    app.poll_and_sync(0.0);
    assert!(!app.vm().crash_recovery.open);

    app.dispatch_actions(&[V2Action::OpenProject {
        folder: Some(crashed.clone()),
    }]);
    assert!(
        app_until(&mut app, |app| app.vm().crash_recovery.open),
        "opening a project with a dirty journal did not offer recovery"
    );
    let prompt = &app.vm().crash_recovery;
    assert_eq!(prompt.revision, 7);
    assert_eq!(prompt.timestamp_label, "刚刚");
    assert_eq!(prompt.corrupted_reason, None);
    assert!(
        prompt.project_path.contains("crashed"),
        "{}",
        prompt.project_path
    );
    assert!(prompt.checkpoint_file.contains("checkpoint-rev-7"));
}

#[test]
fn a_dirty_journal_is_offered_at_startup() {
    let dir = TempDir::new("offer-startup");
    let crashed = folder_with_dirty_journal(&dir, "crashed");
    let mut app = V2HeadlessApp::open_folder(&crashed, Services::headless()).unwrap();

    assert!(
        app_until(&mut app, |app| app.vm().crash_recovery.open),
        "starting on a project with a dirty journal did not offer recovery"
    );
    assert_eq!(app.vm().crash_recovery.revision, 7);
}

#[test]
fn closing_without_answering_the_recovery_prompt_preserves_the_checkpoint() {
    for wait_for_prompt in [false, true] {
        let dir = TempDir::new("close-before-recovery");
        let folder = folder_with_dirty_journal(&dir, "song");
        let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
        if wait_for_prompt {
            assert!(app_until(&mut app, |a| a.vm().crash_recovery.open));
        }
        app.dispatch_actions(&[V2Action::CloseWindow]);
        assert!(app.controller().should_close());
        drop(app);

        let mut reopened = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
        assert!(app_until(&mut reopened, |a| a.vm().crash_recovery.open));
        reopened.dispatch_actions(&[V2Action::RecoverLastSession]);
        assert!(has_track(reopened.studio(), "Recovered Pad"));
    }
}

#[test]
fn escape_then_close_does_not_discard_the_offered_session() {
    let dir = TempDir::new("escape-prompt");
    let (mut app, crashed) = open_crashed(&dir);
    app.tick(
        1280,
        720,
        1.0,
        1.0 / 60.0,
        &[InputEvent::Key {
            key: purloom_ui_core::Key::Escape,
            mods: Modifiers::default(),
        }],
        1.0,
    );
    app.dispatch_actions(&[V2Action::CloseWindow]);
    assert!(app.controller().should_close());
    drop(app);
    let restored = Studio::recover_from_journal(&crashed).unwrap();
    assert!(restored
        .project
        .tracks()
        .iter()
        .any(|t| t.name == "Recovered Pad"));
}

#[test]
fn project_directories_with_a_purloom_suffix_keep_separate_checkpoints() {
    let dir = TempDir::new("folder-suffix");
    let parent = folder_with_dirty_journal(&dir, "parent");
    for revision in [11, 12] {
        let folder = parent.join(format!("take-{revision}.purloom"));
        create_project(&folder).unwrap();
        let saved =
            Studio::write_recovery_checkpoint_to(&folder, &Project::new(), revision).unwrap();
        assert!(saved.checkpoint_path.starts_with(&folder));
        let file = purloom_app::lifecycle::project_file(&folder);
        assert_eq!(
            Studio::recover_from_journal(&file).unwrap().info.revision,
            revision
        );
        Studio::clear_recovery(&folder).unwrap();
        assert_eq!(
            Studio::recover_from_journal(&parent).unwrap().info.revision,
            7
        );
    }
}

#[test]
fn a_damaged_checkpoint_is_reported_in_chinese_and_not_offered() {
    let dir = TempDir::new("damaged");
    let folder = folder_with_dirty_journal(&dir, "damaged");
    let checkpoint = recovery_dir_for(&folder).join("checkpoint-rev-7.purloom");
    fs::write(&checkpoint, b"{\"truncated\"").unwrap();
    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();

    assert!(
        app_until(&mut app, |app| {
            app.notices().iter().any(|text| text.contains("无法使用"))
        }),
        "a damaged checkpoint was not reported in Chinese: {:?}",
        app.notices()
    );
    assert!(!app.vm().crash_recovery.open);
}

#[test]
fn a_clean_project_is_not_offered_anything() {
    let dir = TempDir::new("offer-none");
    let current = project_folder(&dir, "current");
    let other = project_folder(&dir, "other");
    let mut app = V2HeadlessApp::open_folder(&current, Services::headless()).unwrap();
    app.dispatch_actions(&[V2Action::OpenProject {
        folder: Some(other.clone()),
    }]);
    let opened = app_until(&mut app, |app| {
        app.studio().folder() == Some(other.as_path())
    });
    assert!(opened);
    for _ in 0..40 {
        app.poll_and_sync(0.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!app.vm().crash_recovery.open);
}

#[test]
fn a_clean_exit_is_not_offered_again() {
    let dir = TempDir::new("clean-exit");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));

    ctrl.dispatch_actions(&[V2Action::CloseWindow]);
    ctrl.poll_and_sync(1.0);
    assert!(ctrl.should_close());
    assert_eq!(ctrl.probe_crash_recovery(&folder), RecoveryProbe::Clean);
    drop(ctrl);

    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    for _ in 0..40 {
        app.poll_and_sync(0.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!app.vm().crash_recovery.open);
}

#[test]
fn a_failing_checkpoint_is_reported_once_per_interval() {
    let dir = TempDir::new("failing");
    let folder = project_folder(&dir, "song");
    fs::write(
        folder.join(RECOVERY_DIR_NAME),
        b"a file where the directory belongs",
    )
    .unwrap();
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| failures(ctrl) == 1),
        "the failed checkpoint was never reported"
    );
    pump_for(&mut ctrl, 0.0, SETTLE);
    pump_for(&mut ctrl, 30.0, SETTLE);
    assert_eq!(failures(&ctrl), 1, "retried inside the interval");
    assert!(
        pump_until(&mut ctrl, 61.0, |ctrl| failures(ctrl) == 2),
        "never retried once the interval ran out"
    );
}

#[test]
fn an_unsaved_project_asks_the_host_to_wake_for_the_next_checkpoint() {
    let dir = TempDir::new("wake");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));
    pump_for(&mut ctrl, 1.0, SETTLE);
    assert_eq!(ctrl.poll_and_sync(2.0).wake_at, None);

    add_track(&mut ctrl, "Bass");
    assert_eq!(ctrl.poll_and_sync(10.0).wake_at, Some(60.0));
}

#[test]
fn a_recovered_session_counts_as_unsaved() {
    let dir = TempDir::new("recovered-dirty");
    let folder = folder_with_dirty_journal(&dir, "crashed");
    let mut ctrl = controller(&folder, true);

    ctrl.recover_session_from_journal(&folder).unwrap();
    assert!(has_track(ctrl.studio(), "Recovered Pad"));
    assert!(
        ctrl.studio().is_dirty(),
        "the recovered work exists only in memory"
    );
    ctrl.studio_mut().request(Request::Close);
    assert!(
        ctrl.studio().question().is_some(),
        "closing silently threw the recovered work away"
    );
}

#[test]
fn the_journal_outlives_the_recovery_until_the_session_is_saved() {
    let dir = TempDir::new("outlives");
    let folder = folder_with_dirty_journal(&dir, "crashed");
    let mut ctrl = controller(&folder, false);
    ctrl.recover_session_from_journal(&folder).unwrap();
    pump_for(&mut ctrl, 0.0, SETTLE);
    assert!(matches!(
        ctrl.probe_crash_recovery(&folder),
        RecoveryProbe::Available(_)
    ));

    ctrl.dispatch_actions(&[V2Action::Save]);
    assert!(pump_until(&mut ctrl, 1.0, |ctrl| {
        ctrl.probe_crash_recovery(&folder) == RecoveryProbe::None
    }));
    let reopened = Studio::open_folder(&folder, Services::headless()).unwrap();
    assert!(has_track(&reopened, "Recovered Pad"));
}

fn click(app: &mut V2HeadlessApp, id: WidgetId, now: &mut f64) {
    app.tick(1440, 900, 1.0, 1.0 / 60.0, &[], *now);
    let pos = app
        .workbench()
        .hit_stack()
        .get(id)
        .unwrap_or_else(|| panic!("no hit region for {id:?}"))
        .rect
        .center();
    let at = *now + 0.01;
    let events = [
        InputEvent::PointerMove { pos, time: at },
        InputEvent::PointerDown {
            pos,
            button: PointerButton::Primary,
            mods: Modifiers::default(),
            time: at + 0.01,
        },
        InputEvent::PointerUp {
            pos,
            button: PointerButton::Primary,
            time: at + 0.03,
        },
    ];
    *now = at + 0.04;
    app.tick(1440, 900, 1.0, 1.0 / 60.0, &events, *now);
}

fn open_crashed(dir: &TempDir) -> (V2HeadlessApp, PathBuf) {
    let current = project_folder(dir, "current");
    let crashed = folder_with_dirty_journal(dir, "crashed");
    let mut app = V2HeadlessApp::open_folder(&current, Services::headless()).unwrap();
    app.dispatch_actions(&[V2Action::OpenProject {
        folder: Some(crashed.clone()),
    }]);
    assert!(app_until(&mut app, |app| app.vm().crash_recovery.open));
    (app, crashed)
}

#[test]
fn the_recover_button_brings_the_session_back() {
    let dir = TempDir::new("click-recover");
    let (mut app, crashed) = open_crashed(&dir);
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_RECOVER, &mut now);

    assert!(has_track(app.studio(), "Recovered Pad"));
    assert!(!app.vm().crash_recovery.open);
    assert!(matches!(
        Studio::probe_recovery(&crashed),
        RecoveryProbe::Available(_)
    ));
    assert!(app.studio().is_dirty());
}

#[test]
fn the_discard_button_clears_the_checkpoint() {
    let dir = TempDir::new("click-discard");
    let (mut app, crashed) = open_crashed(&dir);
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_DISCARD, &mut now);

    assert!(!has_track(app.studio(), "Recovered Pad"));
    assert!(!app.vm().crash_recovery.open);
    assert_eq!(Studio::probe_recovery(&crashed), RecoveryProbe::None);
    for _ in 0..40 {
        app.poll_and_sync(0.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(!app.vm().crash_recovery.open);
}

fn toast_text(app: &V2HeadlessApp) -> String {
    app.workbench()
        .active_toast()
        .map(|toast| toast.message.clone())
        .unwrap_or_default()
}

#[test]
fn recovering_is_reported_once_and_in_chinese() {
    let dir = TempDir::new("recover-notice");
    let (mut app, _crashed) = open_crashed(&dir);
    let title = app.vm().crash_recovery.project_title.clone();
    assert!(!title.is_empty());
    let _ = app.take_notices();
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_RECOVER, &mut now);

    assert_eq!(
        app.take_notices(),
        [format!("已恢复未保存的更改：{title}（修订 7）")]
    );
}

#[test]
fn the_toast_after_recovering_is_the_chinese_report() {
    let dir = TempDir::new("recover-toast");
    let (mut app, _crashed) = open_crashed(&dir);
    let title = app.vm().crash_recovery.project_title.clone();
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_RECOVER, &mut now);

    assert_eq!(
        toast_text(&app),
        format!("已恢复未保存的更改：{title}（修订 7）")
    );
}

#[test]
fn discarding_is_reported_in_chinese() {
    let dir = TempDir::new("discard-notice");
    let (mut app, _crashed) = open_crashed(&dir);
    let _ = app.take_notices();
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_DISCARD, &mut now);

    assert_eq!(app.take_notices(), ["已丢弃崩溃恢复检查点"]);
    assert_eq!(toast_text(&app), "已丢弃崩溃恢复检查点");
}

#[test]
fn a_failed_recover_says_so_in_chinese() {
    let dir = TempDir::new("recover-fails");
    let (mut app, crashed) = open_crashed(&dir);
    fs::remove_file(recovery_dir_for(&crashed).join("checkpoint-rev-7.purloom")).unwrap();
    let _ = app.take_notices();
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_RECOVER, &mut now);

    let notices = app.take_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].starts_with("恢复失败："), "{notices:?}");
    assert!(!has_track(app.studio(), "Recovered Pad"));
}

#[cfg(unix)]
#[test]
fn a_failed_discard_says_so_in_chinese() {
    let dir = TempDir::new("discard-fails");
    let (mut app, crashed) = open_crashed(&dir);
    let recovery = recovery_dir_for(&crashed);
    let elsewhere = dir.0.join("elsewhere");
    fs::rename(&recovery, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &recovery).unwrap();
    let _ = app.take_notices();
    let mut now = 1.0;

    click(&mut app, ID_RECOVERY_DISCARD, &mut now);

    let notices = app.take_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].starts_with("丢弃失败："), "{notices:?}");
}

#[test]
fn a_damaged_checkpoint_shows_only_the_start_of_each_hash() {
    let dir = TempDir::new("short-hashes");
    let folder = folder_with_dirty_journal(&dir, "damaged");
    let checkpoint = recovery_dir_for(&folder).join("checkpoint-rev-7.purloom");
    let mut bytes = fs::read(&checkpoint).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x55;
    fs::write(&checkpoint, bytes).unwrap();
    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();

    assert!(
        app_until(&mut app, |app| {
            app.notices().iter().any(|text| text.contains("无法使用"))
        }),
        "{:?}",
        app.notices()
    );

    let warning = app
        .notices()
        .iter()
        .find(|text| text.contains("BLAKE3 mismatch"))
        .cloned()
        .expect("the warning names the BLAKE3 mismatch");
    let hex_after = |label: &str| {
        warning.split(label).nth(1).map_or(0, |rest| {
            rest.chars().take_while(|c| c.is_ascii_hexdigit()).count()
        })
    };
    assert_eq!(hex_after("expected "), 8, "{warning}");
    assert_eq!(hex_after("got "), 8, "{warning}");
}

fn render(project: &Project, folder: &Path) -> Vec<f32> {
    let mut store = AssetStore::new(folder.to_path_buf(), DEFAULT_BUDGET_BYTES);
    prepare_assets(project, &mut store, RATE).unwrap();
    let registry = ModuleRegistry::builtin();
    let compiled = compile_with_project_fades(project, &store, &registry, RATE).unwrap();
    let mut out = Vec::new();
    render_blocks(
        EngineConfig::new(RATE),
        compiled.plan,
        0,
        u64::from(RATE),
        512,
        |chunk| -> Result<(), Infallible> {
            out.extend_from_slice(chunk);
            Ok(())
        },
    )
    .unwrap();
    out
}

fn fingerprint(dir: &TempDir, label: &str, samples: &[f32]) -> String {
    let path = dir.0.join(format!("{label}.f32"));
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    fs::write(&path, bytes).unwrap();
    hash_file(&path).unwrap()
}

fn max_abs_diff(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f32::max)
}

fn set_gain(ctrl: &mut V2Controller, track: TrackId, gain: f32) {
    let applied = ctrl.studio_mut().commit(Command::SetTrackMix {
        id: track,
        mix: TrackMix {
            gain,
            ..TrackMix::default()
        },
    });
    assert!(applied.changed);
}

#[test]
fn a_recovered_project_renders_what_the_checkpoint_held_and_undo_stops_at_the_recovery() {
    let dir = TempDir::new("render");
    let folder = dir.0.join("reference");
    let studio = Studio::create_reference(folder.clone(), Services::headless()).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(true, true));
    let track = ctrl
        .studio()
        .project()
        .tracks()
        .iter()
        .find(|track| track.name.contains("Kick"))
        .unwrap()
        .id;
    let saved = render(ctrl.studio().project(), &folder);

    set_gain(&mut ctrl, track, 0.25);
    let edited_revision = ctrl.studio().revision();
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some_and(|revision| revision >= edited_revision)
    }));
    let at_checkpoint = render(ctrl.studio().project(), &folder);
    assert!(
        max_abs_diff(&saved, &at_checkpoint) > 1e-4,
        "the edit must be audible"
    );
    drop(ctrl);

    let mut after_crash = controller(&folder, false);
    after_crash.recover_session_from_journal(&folder).unwrap();
    let recovered = render(after_crash.studio().project(), &folder);
    assert_eq!(max_abs_diff(&at_checkpoint, &recovered), 0.0);
    assert_eq!(
        fingerprint(&dir, "checkpoint", &at_checkpoint),
        fingerprint(&dir, "recovered", &recovered)
    );

    after_crash.dispatch_actions(&[V2Action::Undo]);
    let undone_at_the_recovery_point = render(after_crash.studio().project(), &folder);
    assert_eq!(max_abs_diff(&recovered, &undone_at_the_recovery_point), 0.0);

    set_gain(&mut after_crash, track, 1.0);
    let edited = render(after_crash.studio().project(), &folder);
    assert!(max_abs_diff(&recovered, &edited) > 1e-4);
    after_crash.dispatch_actions(&[V2Action::Undo]);
    let back = render(after_crash.studio().project(), &folder);
    assert_eq!(max_abs_diff(&recovered, &back), 0.0);
    assert_eq!(
        fingerprint(&dir, "recovered-again", &recovered),
        fingerprint(&dir, "undone", &back)
    );
}

fn busy_controller(folder: &Path) -> V2Controller {
    let mut ctrl = controller(folder, false);
    for index in 0..64u64 {
        add_track(&mut ctrl, &format!("Track {index}"));
        let track = ctrl.studio().project().tracks()[index as usize].id;
        let clip = ClipId(ctrl.studio().project().next_id());
        let added = ctrl.studio_mut().commit(Command::AddNoteClip {
            track,
            start: Tick::ZERO,
            length: Tick(PPQ * 4),
        });
        assert!(added.changed);
        let notes = (0..16u8)
            .map(|step| NewNote {
                start: Tick(i64::from(step) * PPQ / 4),
                length: Tick(PPQ / 8),
                key: 48 + step,
                velocity: 90,
            })
            .collect();
        let added = ctrl.studio_mut().commit(Command::AddNotes { clip, notes });
        assert!(added.changed);
    }
    ctrl
}

fn timed_poll(ctrl: &mut V2Controller, now_s: f64) -> Duration {
    let start = Instant::now();
    ctrl.poll_and_sync(now_s);
    start.elapsed()
}

#[test]
fn a_checkpoint_costs_the_ui_thread_less_than_a_frame() {
    let dir = TempDir::new("cost");
    let folder = project_folder(&dir, "song");
    let mut ctrl = busy_controller(&folder);
    let mut quiet = Duration::MAX;
    for round in 0..12 {
        add_track(&mut ctrl, &format!("Edit {round}"));
        quiet = quiet.min(timed_poll(&mut ctrl, f64::from(round)));
    }

    ctrl.set_settings_runtime(runtime(true, true));
    let mut busy = Duration::MAX;
    let mut now = 1_000.0;
    for round in 0..12 {
        add_track(&mut ctrl, &format!("Checkpointed {round}"));
        now += 61.0;
        busy = busy.min(timed_poll(&mut ctrl, now));
        let revision = ctrl.studio().revision();
        assert!(
            pump_until(&mut ctrl, now, |ctrl| {
                checkpoint_revision(ctrl, &folder).is_some_and(|written| written >= revision)
            }),
            "round {round} never produced a checkpoint"
        );
    }
    let mut idle = Duration::MAX;
    for round in 0..12 {
        idle = idle.min(timed_poll(&mut ctrl, now + 1.0 + f64::from(round)));
    }
    let project = ctrl.studio().project().snapshot();
    let started = Instant::now();
    let info =
        Studio::write_recovery_checkpoint_to(&folder, &project, ctrl.studio().revision()).unwrap();
    let written = started.elapsed();
    let extra = busy.saturating_sub(quiet);
    println!(
        "quiet poll {quiet:?}, idle poll with autosave on {idle:?}, due poll {busy:?}, extra {extra:?}, checkpoint {} bytes written in {written:?}",
        info.checkpoint_bytes
    );
    assert!(
        extra < Duration::from_micros(8_300),
        "the checkpoint decision and snapshot cost {extra:?} on the UI thread"
    );
}

struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(true),
            changed: Condvar::new(),
        })
    }

    fn shut(&self) {
        *self.open.lock().unwrap() = false;
    }

    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.changed.notify_all();
    }

    fn pass(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.changed.wait(open).unwrap();
        }
    }
}

fn gated_controller(folder: &Path, gate: &Arc<Gate>) -> V2Controller {
    let mut services = Services::headless();
    let hook = Arc::clone(gate);
    services.wake = Arc::new(move || hook.pass());
    let studio = Studio::open_folder(folder, services).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(true, true));
    ctrl
}

struct OpenOnDrop(Arc<Gate>);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open();
    }
}

#[test]
fn closing_while_a_checkpoint_is_queued_still_ends_clean() {
    let dir = TempDir::new("close-queued");
    let folder = project_folder(&dir, "song");
    let gate = Gate::new();
    let mut ctrl = gated_controller(&folder, &gate);
    let _reopen = OpenOnDrop(Arc::clone(&gate));
    pump_for(&mut ctrl, 0.0, SETTLE);

    gate.shut();
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));

    add_track(&mut ctrl, "Last edit");
    ctrl.poll_and_sync(61.0);

    let release = {
        let gate = Arc::clone(&gate);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            gate.open();
        })
    };
    ctrl.dispatch_actions(&[V2Action::CloseWindow]);
    ctrl.poll_and_sync(62.0);
    release.join().unwrap();

    assert!(ctrl.should_close());
    pump_for(&mut ctrl, 63.0, SETTLE);
    assert_eq!(ctrl.probe_crash_recovery(&folder), RecoveryProbe::Clean);
}

#[test]
fn a_checkpoint_never_replaces_the_journal_that_is_being_offered() {
    let dir = TempDir::new("offered-journal");
    let crashed = folder_with_dirty_journal(&dir, "crashed");
    let mut ctrl = controller(&crashed, true);
    add_track(&mut ctrl, "Fresh edit");

    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        ctrl.vm().crash_recovery.open
    }));
    pump_for(&mut ctrl, 61.0, SETTLE);
    pump_for(&mut ctrl, 200.0, SETTLE);

    assert_eq!(checkpoint_revision(&ctrl, &crashed), Some(7));
}

#[test]
fn autosave_resumes_once_the_prompt_is_answered() {
    let dir = TempDir::new("resume");
    let (mut app, crashed) = open_crashed(&dir);
    let mut now = 1.0;
    click(&mut app, ID_RECOVERY_DISCARD, &mut now);
    assert_eq!(Studio::probe_recovery(&crashed), RecoveryProbe::None);

    let applied = app.studio_mut().commit(Command::AddTrack {
        name: "After discard".to_owned(),
    });
    assert!(applied.changed);
    assert!(
        app_until(&mut app, |_| {
            matches!(
                Studio::probe_recovery(&crashed),
                RecoveryProbe::Available(_)
            )
        }),
        "autosave stayed off after the prompt was answered"
    );
}

#[test]
fn the_startup_toggle_silences_the_prompt() {
    let dir = TempDir::new("toggle");
    let crashed = folder_with_dirty_journal(&dir, "crashed");
    let studio = Studio::open_folder(&crashed, Services::headless()).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(true, false));

    pump_for(&mut ctrl, 0.0, SETTLE);
    pump_for(&mut ctrl, 61.0, SETTLE);

    assert!(!ctrl.vm().crash_recovery.open);
    assert!(matches!(
        ctrl.probe_crash_recovery(&crashed),
        RecoveryProbe::Available(_)
    ));
    ctrl.dispatch_actions(&[V2Action::CloseWindow]);
    assert!(ctrl.should_close());
    drop(ctrl);
    assert!(matches!(
        Studio::probe_recovery(&crashed),
        RecoveryProbe::Available(_)
    ));
}

struct Turnstile {
    state: Mutex<TurnstileState>,
    changed: Condvar,
    calls: AtomicUsize,
}

struct TurnstileState {
    holding: bool,
    permits: u32,
}

impl Turnstile {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(TurnstileState {
                holding: false,
                permits: 0,
            }),
            changed: Condvar::new(),
            calls: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    fn hold(&self) {
        self.state.lock().unwrap().holding = true;
    }

    fn let_one_through(&self) {
        self.state.lock().unwrap().permits += 1;
        self.changed.notify_all();
    }

    fn release(&self) {
        self.state.lock().unwrap().holding = false;
        self.changed.notify_all();
    }

    fn pass(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().unwrap();
        while state.holding && state.permits == 0 {
            state = self.changed.wait(state).unwrap();
        }
        if state.holding {
            state.permits -= 1;
        }
    }
}

struct ReleaseOnExit(Arc<Turnstile>);

impl Drop for ReleaseOnExit {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn held_worker_after_a_first_checkpoint(
    folder: &Path,
) -> (V2Controller, Arc<Turnstile>, ReleaseOnExit) {
    let turnstile = Turnstile::new();
    let mut services = Services::headless();
    let hook = Arc::clone(&turnstile);
    services.wake = Arc::new(move || hook.pass());
    let studio = Studio::open_folder(folder, services).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(true, true));
    let release = ReleaseOnExit(Arc::clone(&turnstile));
    pump_for(&mut ctrl, 0.0, SETTLE);

    turnstile.hold();
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, folder).is_some()
    }));
    pump_for(&mut ctrl, 0.0, SETTLE);
    (ctrl, turnstile, release)
}

fn held_worker_with_a_save_queued(folder: &Path) -> (V2Controller, Arc<Turnstile>, ReleaseOnExit) {
    let (mut ctrl, turnstile, release) = held_worker_after_a_first_checkpoint(folder);
    add_track(&mut ctrl, "Second edit");
    ctrl.studio_mut().request(Request::Save);
    assert!(ctrl.studio().jobs().saving, "the save is not in flight");
    (ctrl, turnstile, release)
}

#[test]
fn no_checkpoint_is_queued_while_a_save_is_in_flight() {
    let dir = TempDir::new("save-in-flight");
    let folder = project_folder(&dir, "song");
    let (mut ctrl, _turnstile, _release) = held_worker_with_a_save_queued(&folder);

    let queued = ctrl.studio_mut().checkpoint_if_due(1_000.0, 60.0);

    assert!(
        !queued,
        "a checkpoint was queued behind a save that is in flight"
    );
}

#[test]
fn a_save_that_lands_first_is_not_followed_by_a_dirty_journal() {
    let dir = TempDir::new("save-then-checkpoint");
    let folder = project_folder(&dir, "song");
    let (mut ctrl, turnstile, _release) = held_worker_with_a_save_queued(&folder);
    ctrl.poll_and_sync(1_000.0);

    turnstile.let_one_through();
    assert!(
        pump_until(&mut ctrl, 1_000.0, |ctrl| !ctrl.studio().is_dirty()),
        "the save never landed"
    );
    turnstile.release();
    pump_for(&mut ctrl, 2_000.0, Duration::from_millis(500));

    assert_eq!(ctrl.probe_crash_recovery(&folder), RecoveryProbe::None);
}

#[test]
fn the_interval_never_drops_below_fifteen_seconds() {
    let dir = TempDir::new("floor");
    let folder = project_folder(&dir, "song");
    let studio = Studio::open_folder(&folder, Services::headless()).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    let mut settings = runtime(true, true);
    settings.profile.autosave_interval_secs = 1;
    ctrl.set_settings_runtime(settings);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));
    let first = checkpoint_revision(&ctrl, &folder).unwrap();

    add_track(&mut ctrl, "Bass");
    pump_for(&mut ctrl, 14.9, SETTLE);
    assert_eq!(
        checkpoint_revision(&ctrl, &folder),
        Some(first),
        "written before the fifteen second floor"
    );
    assert!(
        pump_until(&mut ctrl, 15.0, |ctrl| {
            checkpoint_revision(ctrl, &folder).is_some_and(|revision| revision > first)
        }),
        "not written once the fifteen second floor had passed"
    );
}

fn not_offered(folder: &Path) -> bool {
    !matches!(Studio::probe_recovery(folder), RecoveryProbe::Available(_))
}

fn undone_to_the_saved_state(ctrl: &mut V2Controller, folder: &Path) {
    add_track(ctrl, "Pad");
    assert!(pump_until(ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, folder).is_some()
    }));
    assert!(ctrl.studio_mut().undo().changed);
    assert!(!ctrl.studio().is_dirty());
}

#[test]
fn undoing_back_to_the_saved_state_retires_the_checkpoint() {
    let dir = TempDir::new("undo-to-saved");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    undone_to_the_saved_state(&mut ctrl, &folder);

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| {
            checkpoint_revision(ctrl, &folder).is_none()
        }),
        "the checkpoint of the undone edit is still there"
    );
    drop(ctrl);
    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    for _ in 0..40 {
        app.poll_and_sync(0.0);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        !app.vm().crash_recovery.open,
        "the undone edit is offered after a crash"
    );
}

#[test]
fn editing_again_after_the_retire_writes_a_fresh_checkpoint() {
    let dir = TempDir::new("redo-after-retire");
    let folder = project_folder(&dir, "song");
    let mut ctrl = controller(&folder, true);
    undone_to_the_saved_state(&mut ctrl, &folder);
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_none()
    }));

    assert!(ctrl.studio_mut().redo().changed);

    assert!(
        pump_until(&mut ctrl, 61.0, |ctrl| {
            checkpoint_revision(ctrl, &folder).is_some()
        }),
        "the redone edit was never checkpointed"
    );
}

#[test]
fn a_checkpoint_that_lands_after_the_undo_is_retired_too() {
    let dir = TempDir::new("undo-in-flight");
    let folder = project_folder(&dir, "song");
    let (mut ctrl, turnstile, _release) = held_worker_after_a_first_checkpoint(&folder);
    add_track(&mut ctrl, "Second edit");
    ctrl.poll_and_sync(61.0);
    assert!(ctrl.studio_mut().undo().changed);
    assert!(ctrl.studio_mut().undo().changed);
    assert!(!ctrl.studio().is_dirty());

    turnstile.release();

    assert!(
        pump_until(&mut ctrl, 61.0, |ctrl| {
            checkpoint_revision(ctrl, &folder).is_none()
        }),
        "the checkpoint that landed after the undo is still there"
    );
}

#[test]
fn save_as_retires_the_checkpoint_of_the_folder_it_left() {
    let dir = TempDir::new("save-as");
    let old = project_folder(&dir, "old");
    let new = dir.0.join("new");
    let mut ctrl = controller(&old, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &old).is_some()
    }));

    ctrl.studio_mut().save_as(new.clone()).unwrap();

    assert!(
        not_offered(&old),
        "the old folder still offers the edit that was saved elsewhere"
    );
    assert_eq!(Studio::probe_recovery(&new), RecoveryProbe::None);
}

#[test]
fn save_as_waits_for_a_checkpoint_in_flight_before_it_retires_the_old_folder() {
    let dir = TempDir::new("save-as-in-flight");
    let old = project_folder(&dir, "old");
    let new = dir.0.join("new");
    let (mut ctrl, turnstile, _release) = held_worker_after_a_first_checkpoint(&old);
    add_track(&mut ctrl, "Second edit");
    ctrl.poll_and_sync(61.0);
    let release = {
        let turnstile = Arc::clone(&turnstile);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            turnstile.release();
        })
    };

    ctrl.studio_mut().save_as(new.clone()).unwrap();
    release.join().unwrap();
    pump_for(&mut ctrl, 62.0, SETTLE);

    assert!(
        not_offered(&old),
        "a checkpoint that was in flight put the journal back"
    );
}

#[test]
fn a_failed_save_as_leaves_the_old_checkpoint_alone() {
    let dir = TempDir::new("save-as-fails");
    let old = project_folder(&dir, "old");
    let mut ctrl = controller(&old, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &old).is_some()
    }));
    let blocker = dir.0.join("blocker");
    fs::write(&blocker, b"a file").unwrap();

    assert!(ctrl.studio_mut().save_as(blocker.join("inside")).is_err());

    assert!(checkpoint_revision(&ctrl, &old).is_some());
}

fn dirty_with_a_checkpoint(dir: &TempDir) -> (V2Controller, PathBuf, PathBuf) {
    let old = project_folder(dir, "old");
    let other = project_folder(dir, "other");
    let mut ctrl = controller(&old, true);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &old).is_some()
    }));
    (ctrl, old, other)
}

#[test]
fn a_project_cannot_be_created_or_saved_inside_recovery_storage() {
    let dir = TempDir::new("recovery-destination");
    let (mut ctrl, old, _) = dirty_with_a_checkpoint(&dir);
    let recovery = recovery_dir_for(&old);
    let target = recovery.join("copy");
    fs::create_dir(&target).unwrap();
    let before = Studio::recover_from_journal(&old).unwrap().info;
    assert!(ctrl.studio_mut().save_as(target.clone()).is_err());
    assert!(create_project(&recovery.join("new")).is_err());
    assert_eq!(ctrl.studio().folder(), Some(old.as_path()));
    assert!(ctrl.studio().is_dirty());
    assert_eq!(Studio::recover_from_journal(&old).unwrap().info, before);
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(!recovery.join("new").exists());
}

#[cfg(unix)]
#[test]
fn a_folder_alias_does_not_turn_recovery_storage_into_a_save_destination() {
    let dir = TempDir::new("recovery-destination-alias");
    let (mut ctrl, old, _) = dirty_with_a_checkpoint(&dir);
    let alias = dir.0.join("destination");
    std::os::unix::fs::symlink(recovery_dir_for(&old), &alias).unwrap();
    let target = alias.join("new").join("copy");
    assert!(create_project(&target).is_err());
    assert!(ctrl.studio_mut().save_as(target).is_err());
    assert!(!alias.join("new").exists());
    assert!(checkpoint_revision(&ctrl, &old).is_some());
}

#[test]
fn discarding_and_opening_another_project_retires_the_old_checkpoint() {
    let dir = TempDir::new("discard-then-open");
    let (mut ctrl, old, other) = dirty_with_a_checkpoint(&dir);

    ctrl.studio_mut().request(Request::Open {
        folder: other.clone(),
    });
    ctrl.studio_mut().answer(Choice::Discard);

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| {
            ctrl.studio().folder() == Some(other.as_path())
        }),
        "the other project never opened"
    );
    assert!(not_offered(&old), "the discarded edit is still offered");
}

#[test]
fn cancelling_the_open_keeps_the_checkpoint_of_the_project_that_stays() {
    let dir = TempDir::new("cancel-open");
    let (mut ctrl, old, other) = dirty_with_a_checkpoint(&dir);

    ctrl.studio_mut().request(Request::Open { folder: other });
    ctrl.studio_mut().answer(Choice::Cancel);
    pump_for(&mut ctrl, 0.0, SETTLE);

    assert_eq!(ctrl.studio().folder(), Some(old.as_path()));
    assert!(checkpoint_revision(&ctrl, &old).is_some());
}

#[test]
fn reopening_the_same_folder_after_a_discard_keeps_the_journal_the_prompt_points_to() {
    let dir = TempDir::new("discard-reopen");
    let (mut ctrl, old, _other) = dirty_with_a_checkpoint(&dir);
    let before = ctrl.studio().generation();

    ctrl.studio_mut().request(Request::Open {
        folder: old.clone(),
    });
    ctrl.studio_mut().answer(Choice::Discard);

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| ctrl.vm().crash_recovery.open),
        "the reopened folder did not offer its checkpoint"
    );
    assert_ne!(ctrl.studio().generation(), before);
    assert!(checkpoint_revision(&ctrl, &old).is_some());
}

#[test]
fn no_checkpoint_is_queued_while_an_open_is_in_flight() {
    let dir = TempDir::new("open-in-flight");
    let old = project_folder(&dir, "old");
    let other = project_folder(&dir, "other");
    let (mut ctrl, _turnstile, _release) = held_worker_after_a_first_checkpoint(&old);
    add_track(&mut ctrl, "Second edit");
    ctrl.studio_mut().request(Request::Open { folder: other });
    ctrl.studio_mut().answer(Choice::Discard);

    let queued = ctrl.studio_mut().checkpoint_if_due(1_000.0, 60.0);

    assert!(
        !queued,
        "a checkpoint was queued behind an open that is in flight"
    );
}

#[test]
fn an_open_that_lands_first_is_not_followed_by_a_dirty_journal_of_the_old_project() {
    let dir = TempDir::new("open-then-checkpoint");
    let old = project_folder(&dir, "old");
    let other = project_folder(&dir, "other");
    let (mut ctrl, turnstile, _release) = held_worker_after_a_first_checkpoint(&old);
    add_track(&mut ctrl, "Second edit");
    ctrl.studio_mut().request(Request::Open {
        folder: other.clone(),
    });
    ctrl.studio_mut().answer(Choice::Discard);
    ctrl.poll_and_sync(1_000.0);

    turnstile.let_one_through();
    assert!(
        pump_until(&mut ctrl, 1_000.0, |ctrl| {
            ctrl.studio().folder() == Some(other.as_path())
        }),
        "the other project never opened"
    );
    turnstile.release();
    pump_for(&mut ctrl, 2_000.0, Duration::from_millis(500));

    assert!(
        not_offered(&old),
        "a checkpoint queued behind the open wrote the discarded edit back"
    );
}

#[test]
fn retiring_a_checkpoint_does_not_repeat_while_the_project_stays_clean() {
    let dir = TempDir::new("retire-once");
    let folder = project_folder(&dir, "song");
    let wakes = Arc::new(AtomicUsize::new(0));
    let mut services = Services::headless();
    let counter = Arc::clone(&wakes);
    services.wake = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let studio = Studio::open_folder(&folder, services).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(true, true));
    undone_to_the_saved_state(&mut ctrl, &folder);
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_none()
    }));
    pump_for(&mut ctrl, 0.0, SETTLE);
    let settled = wakes.load(Ordering::SeqCst);

    pump_for(&mut ctrl, 1.0, SETTLE);

    assert_eq!(
        wakes.load(Ordering::SeqCst),
        settled,
        "polling a clean project keeps queueing work for the project worker"
    );
}

#[cfg(unix)]
#[test]
fn reopening_the_same_folder_under_another_name_keeps_the_journal_the_prompt_points_to() {
    let dir = TempDir::new("discard-reopen-alias");
    let (mut ctrl, old, _other) = dirty_with_a_checkpoint(&dir);
    let alias = dir.0.join("alias");
    std::os::unix::fs::symlink(&old, &alias).unwrap();
    let before = ctrl.studio().generation();

    ctrl.studio_mut().request(Request::Open {
        folder: alias.clone(),
    });
    ctrl.studio_mut().answer(Choice::Discard);

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| ctrl.vm().crash_recovery.open),
        "the folder reopened under a link name did not offer its checkpoint"
    );
    assert_ne!(ctrl.studio().generation(), before);
    assert_eq!(ctrl.studio().folder(), Some(alias.as_path()));
    assert!(
        checkpoint_revision(&ctrl, &old).is_some(),
        "the journal the prompt points to was removed"
    );
}

#[test]
fn discarding_a_recovered_session_and_opening_another_project_retires_its_journal() {
    let dir = TempDir::new("discard-recovered");
    let crashed = folder_with_dirty_journal(&dir, "crashed");
    let other = project_folder(&dir, "other");
    let mut ctrl = controller(&crashed, false);
    ctrl.recover_session_from_journal(&crashed).unwrap();
    assert!(
        ctrl.studio().is_dirty(),
        "the recovered work exists only in memory"
    );

    ctrl.studio_mut().request(Request::Open {
        folder: other.clone(),
    });
    ctrl.studio_mut().answer(Choice::Discard);

    assert!(
        pump_until(&mut ctrl, 0.0, |ctrl| {
            ctrl.studio().folder() == Some(other.as_path())
        }),
        "the other project never opened"
    );
    assert!(
        not_offered(&crashed),
        "the recovered work that was discarded is offered again"
    );
}

#[test]
fn a_clear_that_lands_after_the_project_changed_leaves_the_new_checkpoint_state_alone() {
    let dir = TempDir::new("stale-clear");
    let old = project_folder(&dir, "old");
    let fresh = dir.0.join("fresh");
    let (mut ctrl, turnstile, _release) = held_worker_after_a_first_checkpoint(&old);
    assert!(ctrl.studio_mut().undo().changed);
    assert!(!ctrl.studio().is_dirty());
    ctrl.poll_and_sync(1.0);
    let before = ctrl.studio().generation();
    ctrl.studio_mut().request(Request::New {
        folder: fresh.clone(),
    });
    assert_ne!(ctrl.studio().generation(), before);
    add_track(&mut ctrl, "Fresh edit");
    ctrl.poll_and_sync(100.0);
    let calls = turnstile.calls();

    turnstile.let_one_through();
    assert!(
        pump_until(&mut ctrl, 100.0, |_| turnstile.calls() > calls),
        "the clear of the old folder never ran"
    );
    ctrl.poll_and_sync(100.0);

    assert!(
        !ctrl.studio_mut().checkpoint_if_due(1_000.0, 60.0),
        "the clear of the old project reset the checkpoint that is in flight for the new one"
    );
}

#[test]
fn a_finished_save_forgets_the_checkpoint_it_removed() {
    let dir = TempDir::new("save-forgets");
    let folder = project_folder(&dir, "song");
    let wakes = Arc::new(AtomicUsize::new(0));
    let mut services = Services::headless();
    let counter = Arc::clone(&wakes);
    services.wake = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let studio = Studio::open_folder(&folder, services).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    ctrl.set_settings_runtime(runtime(true, true));
    pump_for(&mut ctrl, 0.0, SETTLE);
    add_track(&mut ctrl, "Pad");
    assert!(pump_until(&mut ctrl, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &folder).is_some()
    }));
    pump_for(&mut ctrl, 0.0, SETTLE);
    let before = wakes.load(Ordering::SeqCst);

    ctrl.studio_mut().request(Request::Save);
    assert!(
        pump_until(&mut ctrl, 1.0, |ctrl| !ctrl.studio().is_dirty()),
        "the save never landed"
    );
    pump_for(&mut ctrl, 1.0, SETTLE);

    assert_eq!(
        wakes.load(Ordering::SeqCst) - before,
        1,
        "a finished save queues more work for the project worker than the save itself"
    );
}

#[test]
fn unsaved_starter_session_writes_checkpoint_and_recovers_on_next_startup_then_cleans_up_on_save_as(
) {
    let dir = TempDir::new("unsaved-starter-recover");
    let unsaved_root = dir.0.join("unsaved-recovery");
    let starter_a = dir.0.join("starter_a");
    fs::create_dir_all(&starter_a).unwrap();

    let studio_a = Studio::create_starter(starter_a.clone(), Services::headless()).unwrap();
    let mut ctrl_a = V2Controller::new(
        studio_a,
        Some(starter_a.clone()),
        true,
        Box::new(QueuedV2Dialogs::default()),
    );
    ctrl_a.enable_unsaved_recovery_in(unsaved_root.clone());
    ctrl_a.set_settings_runtime(runtime(true, true));
    pump_for(&mut ctrl_a, 0.0, SETTLE);

    add_track(&mut ctrl_a, "Unsaved Idea");
    let slot = ctrl_a
        .studio()
        .recovery_folder_override()
        .expect("starter recovery slot allocated")
        .to_path_buf();
    assert!(
        pump_until(&mut ctrl_a, 0.0, |ctrl| {
            checkpoint_revision(ctrl, &slot).is_some()
        }),
        "unsaved starter session never wrote a checkpoint"
    );

    // Drop while dirty to simulate a crash (ephemeral starter dir is wiped, unsaved slot survives).
    drop(ctrl_a);
    assert!(!starter_a.exists());
    assert!(matches!(
        Studio::probe_recovery(&slot),
        RecoveryProbe::Available(_)
    ));

    // Next startup launches a fresh starter session and detects the dirty unsaved checkpoint.
    let mut app_b = V2HeadlessApp::new_starter(Services::headless()).unwrap();
    app_b
        .controller_mut()
        .enable_unsaved_recovery_in(unsaved_root.clone());
    app_b
        .controller_mut()
        .set_settings_runtime(runtime(true, true));

    assert!(
        pump_until(app_b.controller_mut(), 0.0, |ctrl| ctrl
            .vm()
            .crash_recovery
            .open),
        "startup did not offer unsaved starter checkpoint"
    );

    let mut now = 1.0;
    click(&mut app_b, ID_RECOVERY_RECOVER, &mut now);
    assert!(
        app_b
            .studio()
            .project()
            .tracks()
            .iter()
            .any(|t| t.name == "Unsaved Idea"),
        "recovered starter session missing edited track"
    );
    assert!(app_b.studio().is_dirty());
    assert!(
        app_b
            .controller()
            .notices()
            .iter()
            .any(|n| n.contains("已恢复未保存的更改")),
        "expected Chinese recovery notice, got {:?}",
        app_b.controller().notices()
    );

    let saved_dest = dir.0.join("saved_song");
    app_b.studio_mut().save_as(saved_dest).unwrap();
    assert!(
        purloom_app::studio::recovery::probe_latest_unsaved_recovery(&unsaved_root, None).is_none(),
        "unsaved recovery slot should be removed after Save As"
    );
    assert!(!slot.exists(), "unsaved recovery slot directory leaked");
}

#[test]
fn unsaved_starter_checkpoint_is_cleaned_up_on_discard_and_on_clean_close() {
    let dir = TempDir::new("unsaved-starter-discard");
    let unsaved_root = dir.0.join("unsaved-recovery");

    // 1) Crash with dirty unsaved checkpoint, then discard from prompt on next startup.
    let starter_a = dir.0.join("starter_a");
    fs::create_dir_all(&starter_a).unwrap();
    let studio_a = Studio::create_starter(starter_a.clone(), Services::headless()).unwrap();
    let mut ctrl_a = V2Controller::new(
        studio_a,
        Some(starter_a),
        true,
        Box::new(QueuedV2Dialogs::default()),
    );
    ctrl_a.enable_unsaved_recovery_in(unsaved_root.clone());
    ctrl_a.set_settings_runtime(runtime(true, true));
    pump_for(&mut ctrl_a, 0.0, SETTLE);
    add_track(&mut ctrl_a, "Discard Me");
    let slot_a = ctrl_a
        .studio()
        .recovery_folder_override()
        .unwrap()
        .to_path_buf();
    assert!(pump_until(&mut ctrl_a, 0.0, |ctrl| {
        checkpoint_revision(ctrl, &slot_a).is_some()
    }));
    drop(ctrl_a);

    let mut app_b = V2HeadlessApp::new_starter(Services::headless()).unwrap();
    app_b
        .controller_mut()
        .enable_unsaved_recovery_in(unsaved_root.clone());
    app_b
        .controller_mut()
        .set_settings_runtime(runtime(true, true));
    assert!(pump_until(app_b.controller_mut(), 0.0, |ctrl| {
        ctrl.vm().crash_recovery.open
    }));
    let mut now = 1.0;
    click(&mut app_b, ID_RECOVERY_DISCARD, &mut now);
    assert!(!slot_a.exists(), "discard should remove unsaved slot dir");
    assert!(
        purloom_app::studio::recovery::probe_latest_unsaved_recovery(&unsaved_root, None).is_none()
    );

    // 2) Clean close without unsaved changes (edit -> undo -> drop) leaves no dirty checkpoint.
    add_track(app_b.controller_mut(), "Temporary");
    assert!(app_b.studio_mut().undo().changed);
    assert!(!app_b.studio().is_dirty());
    drop(app_b);
    assert!(
        purloom_app::studio::recovery::probe_latest_unsaved_recovery(&unsaved_root, None).is_none()
    );
}

fn nested_starter(base: &Path, name: &str) -> V2Controller {
    let root = base.join(name);
    let folder = root.join("Solstice Drift");
    let studio = Studio::create_reference(folder, Services::headless()).unwrap();
    let mut ctrl = V2Controller::new(
        studio,
        Some(root),
        true,
        Box::new(QueuedV2Dialogs::default()),
    );
    ctrl.enable_unsaved_recovery_in(base.join("unsaved-recovery"));
    ctrl.set_settings_runtime(runtime(true, true));
    ctrl
}

fn wait_for_slot(ctrl: &mut V2Controller) -> PathBuf {
    let slot = ctrl.studio().recovery_folder_override().unwrap().to_owned();
    assert!(
        pump_until(ctrl, 61.0, |c| {
            checkpoint_revision(c, &slot) == Some(c.studio().revision())
        }),
        "{:?}",
        ctrl.notices()
    );
    slot
}

#[test]
fn q7_recovery_restores_imports_and_recordings_after_the_old_starter_was_removed() {
    use purloom_audio_io::{encode_wav, Dither, OutputFormat, RecordingWav};
    use purloom_core::AssetStatus;

    let dir = TempDir::new("starter-media");
    let mut first = nested_starter(&dir.0, "first");
    let source = dir.0.join("idea.wav");
    fs::write(
        &source,
        encode_wav(&[0.25; 2048], 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    let initial = first.studio().project().assets().len();
    first.studio_mut().request(Request::Import {
        files: vec![source.clone()],
    });
    assert!(pump_until(&mut first, 0.0, |c| c
        .studio()
        .project()
        .assets()
        .len()
        == initial + 1));
    fs::remove_file(source).unwrap();
    let mut take = RecordingWav::create(first.studio().folder().unwrap(), RATE, 1).unwrap();
    take.write_frames(&[-0.5; 1024]).unwrap();
    let wav = take
        .finish()
        .unwrap()
        .publish(first.studio().project())
        .unwrap()
        .keep();
    assert!(first.studio_mut().commit(wav.add_asset()).changed);
    let assets = first.studio().project().assets().clone();
    assert_eq!(assets.len(), initial + 2);
    let old_slot = wait_for_slot(&mut first);
    drop(first);
    assert!(!dir.0.join("first").exists());

    let mut second = nested_starter(&dir.0, "second");
    assert!(pump_until(&mut second, 0.0, |c| c.vm().crash_recovery.open));
    second.recover_session_from_journal(&old_slot).unwrap();
    let folder = second.studio().folder().unwrap();
    assert_eq!(folder.parent(), Some(dir.0.join("second").as_path()));
    assert_ne!(folder, dir.0.join("second/Solstice Drift"));
    assert_eq!(second.studio().project().assets(), &assets);
    for asset in assets.values() {
        assert_eq!(
            hash_file(&folder.join(&asset.rel_path)).unwrap(),
            asset.content_hash
        );
        assert_eq!(
            second.studio().statuses().get(&asset.id),
            Some(&AssetStatus::Ok)
        );
    }
    let new_slot = second
        .studio()
        .recovery_folder_override()
        .unwrap()
        .to_owned();
    assert_ne!(old_slot, new_slot);
    assert!(!old_slot.exists());
    drop(second);
    assert!(matches!(
        Studio::probe_recovery(&new_slot),
        RecoveryProbe::Available(_)
    ));

    let mut third = nested_starter(&dir.0, "third");
    assert!(pump_until(&mut third, 0.0, |c| c.vm().crash_recovery.open));
    third.recover_session_from_journal(&new_slot).unwrap();
    let saved = dir.0.join("saved");
    third.studio_mut().save_as(saved.clone()).unwrap();
    drop(third);
    let reopened = Studio::open_folder(&saved, Services::headless()).unwrap();
    assert_eq!(reopened.project().assets(), &assets);
    for asset in assets.values() {
        assert_eq!(
            hash_file(&saved.join(&asset.rel_path)).unwrap(),
            asset.content_hash
        );
    }
    assert!(
        purloom_app::studio::recovery::probe_latest_unsaved_recovery(
            &dir.0.join("unsaved-recovery"),
            None
        )
        .is_none()
    );
}

#[test]
fn q7_live_and_offered_slots_cannot_be_taken_until_the_owner_exits() {
    use purloom_app::studio::recovery::{
        probe_latest_unsaved_recovery, remove_unsaved_recovery_slot,
    };
    use std::io::{BufRead, BufReader};
    use std::process::{Command as Process, Stdio};

    const CHILD_ROOT: &str = "PURLOOM_TEST_Q7_CHILD_ROOT";
    if let Some(base) = std::env::var_os(CHILD_ROOT) {
        let mut owner = nested_starter(Path::new(&base), "owner");
        add_track(&mut owner, "In use");
        println!("q7-slot={}", wait_for_slot(&mut owner).display());
        std::io::stdin().read_line(&mut String::new()).unwrap();
        return;
    }
    let dir = TempDir::new("starter-lease");
    let root = dir.0.join("unsaved-recovery");
    let mut child = Process::new(std::env::current_exe().unwrap())
        .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
        .env(CHILD_ROOT, &dir.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let slot = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .find_map(|line| {
            line.unwrap()
                .split_once("q7-slot=")
                .map(|(_, path)| PathBuf::from(path))
        })
        .expect("child wrote a checkpoint");
    let visible = probe_latest_unsaved_recovery(&root, None);
    let removed = remove_unsaved_recovery_slot(&slot);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(visible.is_none(), "live slot offered: {visible:?}");
    assert!(removed.is_err());
    assert_eq!(probe_latest_unsaved_recovery(&root, None).unwrap().0, slot);
    let mut claimant = nested_starter(&dir.0, "claimant");
    assert!(pump_until(&mut claimant, 0.0, |c| c
        .vm()
        .crash_recovery
        .open));
    assert!(probe_latest_unsaved_recovery(&root, None).is_none());
    let mut other = nested_starter(&dir.0, "other");
    assert!(Studio::write_recovery_checkpoint_to(&slot, &Project::new(), 99).is_err());
    assert!(Studio::clear_recovery(&slot).is_err());
    assert!(Studio::mark_recovery_clean_shutdown_at(&slot, 99).is_err());
    assert!(other.discard_crash_recovery(&slot).is_err());
    assert!(other.recover_session_from_journal(&slot).is_err());
    drop(claimant);
    other.recover_session_from_journal(&slot).unwrap();
    assert!(has_track(other.studio(), "In use"));
}

#[test]
fn q7_only_a_successful_replacement_discards_the_unsaved_slot() {
    let dir = TempDir::new("starter-replaced");
    let mut ctrl = nested_starter(&dir.0, "first");
    add_track(&mut ctrl, "Keep until replaced");
    let slot = wait_for_slot(&mut ctrl);
    let other = project_folder(&dir, "other");
    ctrl.studio_mut().request(Request::Open {
        folder: other.clone(),
    });
    ctrl.studio_mut().answer(Choice::Cancel);
    assert!(checkpoint_revision(&ctrl, &slot).is_some());
    ctrl.studio_mut().request(Request::Open {
        folder: dir.0.join("missing"),
    });
    ctrl.studio_mut().answer(Choice::Discard);
    assert!(pump_until(&mut ctrl, 61.0, |c| !c.studio().jobs().opening));
    assert!(checkpoint_revision(&ctrl, &slot).is_some());
    ctrl.studio_mut().request(Request::Open {
        folder: other.clone(),
    });
    ctrl.studio_mut().answer(Choice::Discard);
    assert!(pump_until(&mut ctrl, 61.0, |c| c.studio().folder()
        == Some(other.as_path())));
    drop(ctrl);
    assert!(!slot.exists(), "discarded starter offered again");
}

#[test]
fn q7_missing_media_does_not_replace_a_recoverable_checkpoint() {
    let dir = TempDir::new("starter-missing");
    let mut ctrl = nested_starter(&dir.0, "first");
    add_track(&mut ctrl, "Valid");
    let slot = wait_for_slot(&mut ctrl);
    let old_revision = ctrl.studio().revision();
    assert!(
        ctrl.studio_mut()
            .commit(Command::AddAsset {
                rel_path: "media/missing.wav".into(),
                content_hash: "a".repeat(64),
                channels: 1,
                sample_rate: RATE,
                frames: 1024,
            })
            .changed
    );
    assert!(ctrl.write_recovery_checkpoint_now().is_err());
    assert_eq!(checkpoint_revision(&ctrl, &slot), Some(old_revision));
}

#[test]
fn q7_slow_checkpoint_cannot_recreate_a_slot_after_save_as() {
    let dir = TempDir::new("starter-in-flight");
    let folder = project_folder(&dir, "starter");
    let gate = Gate::new();
    let mut ctrl = gated_controller(&folder, &gate);
    ctrl.enable_unsaved_recovery_in(dir.0.join("unsaved-recovery"));
    let _release = OpenOnDrop(Arc::clone(&gate));
    pump_for(&mut ctrl, 0.0, SETTLE);
    gate.shut();
    add_track(&mut ctrl, "First");
    let slot = wait_for_slot(&mut ctrl);
    pump_for(&mut ctrl, 61.0, SETTLE);
    add_track(&mut ctrl, "Second");
    assert!(ctrl.studio_mut().checkpoint_if_due(125.0, 60.0));
    let release = thread::spawn(move || {
        thread::sleep(Duration::from_millis(3200));
        gate.open();
    });
    ctrl.studio_mut().save_as(dir.0.join("new")).unwrap();
    release.join().unwrap();
    drop(ctrl);
    assert!(!slot.exists(), "late checkpoint revived the old slot");
}

#[test]
fn q7_startup_scans_slots_when_the_project_worker_reaches_the_probe() {
    let dir = TempDir::new("starter-worker-scan");
    let root = dir.0.join("unsaved-recovery");
    let folder = project_folder(&dir, "starter");
    let turnstile = Turnstile::new();
    let mut services = Services::headless();
    let wake = Arc::clone(&turnstile);
    services.wake = Arc::new(move || {
        if thread::current().name() == Some("purloom-project") {
            wake.pass();
        }
    });
    let studio = Studio::open_folder(&folder, services).unwrap();
    let mut ctrl = V2Controller::new(studio, None, true, Box::new(QueuedV2Dialogs::default()));
    let _release = ReleaseOnExit(Arc::clone(&turnstile));
    ctrl.set_settings_runtime(runtime(true, true));
    turnstile.hold();
    assert!(pump_until(&mut ctrl, 0.0, |_| turnstile.calls() > 0));
    ctrl.poll_and_sync(0.0);
    ctrl.enable_unsaved_recovery_in(root.clone());
    ctrl.poll_and_sync(0.0);
    let slot = purloom_app::studio::recovery::next_unsaved_recovery_slot(&root);
    Studio::write_recovery_checkpoint_to(&slot, &Project::new(), 23).unwrap();
    turnstile.release();
    assert!(pump_until(&mut ctrl, 0.0, |c| c.vm().crash_recovery.open));
    assert_eq!(ctrl.vm().crash_recovery.revision, 23);
}

fn changed_starter_offer_keeps_the_new_take(discard: bool) {
    let dir = TempDir::new("starter-changed");
    let mut writer = nested_starter(&dir.0, "writer");
    let slot = writer
        .studio()
        .recovery_folder_override()
        .unwrap()
        .to_owned();
    add_track(&mut writer, "First idea");
    let old = writer.write_recovery_checkpoint_now().unwrap();
    let old_manifest = fs::read(&old.journal_path).unwrap();
    let old_snapshot = fs::read(&old.checkpoint_path).unwrap();

    let mut take =
        purloom_audio_io::RecordingWav::create(writer.studio().folder().unwrap(), RATE, 1).unwrap();
    take.write_frames(&[0.375; 2048]).unwrap();
    let wav = take
        .finish()
        .unwrap()
        .publish(writer.studio().project())
        .unwrap()
        .keep();
    assert!(writer.studio_mut().commit(wav.add_asset()).changed);
    let current = writer.write_recovery_checkpoint_now().unwrap();
    let current_manifest = fs::read(&current.journal_path).unwrap();
    drop(writer);

    fs::write(&old.checkpoint_path, old_snapshot).unwrap();
    fs::write(&old.journal_path, old_manifest).unwrap();
    let mut viewer = nested_starter(&dir.0, "viewer");
    assert!(pump_until(&mut viewer, 0.0, |c| c.vm().crash_recovery.open));
    assert_eq!(viewer.vm().crash_recovery.revision, old.revision);
    let generation = viewer.studio().generation();
    fs::write(&current.journal_path, &current_manifest).unwrap();
    let result = if discard {
        viewer.discard_crash_recovery(&slot)
    } else {
        viewer.recover_session_from_journal(&slot).map(|_| ())
    };
    assert!(
        result.is_err(),
        "an old prompt acted on a different recording"
    );
    assert_eq!(viewer.studio().generation(), generation);
    assert_eq!(fs::read(&current.journal_path).unwrap(), current_manifest);
    let backup = recovery_dir_for(&slot)
        .join("assets")
        .join(&wav.content_hash);
    assert_eq!(hash_file(&backup).unwrap(), wav.content_hash);
    drop(viewer);

    let mut reopened = nested_starter(&dir.0, "reopened");
    assert!(pump_until(&mut reopened, 0.0, |c| c
        .vm()
        .crash_recovery
        .open));
    assert_eq!(reopened.vm().crash_recovery.revision, current.revision);
    reopened.recover_session_from_journal(&slot).unwrap();
    let saved = dir.0.join("saved");
    reopened.studio_mut().save_as(saved.clone()).unwrap();
    drop(reopened);
    let song = Studio::open_folder(&saved, Services::headless()).unwrap();
    assert!(has_track(&song, "First idea"));
    assert_eq!(
        hash_file(&saved.join(wav.rel_path)).unwrap(),
        wav.content_hash
    );
}

#[test]
fn q7_stale_starter_prompt_cannot_discard_a_new_take() {
    changed_starter_offer_keeps_the_new_take(true);
}

#[test]
fn q7_stale_starter_prompt_cannot_restore_an_unseen_take() {
    changed_starter_offer_keeps_the_new_take(false);
}

#[test]
fn q7_stale_starter_prompt_cannot_discard_replaced_snapshot_bytes() {
    let dir = TempDir::new("starter-changed-snapshot");
    let mut writer = nested_starter(&dir.0, "writer");
    add_track(&mut writer, "Original");
    let slot = wait_for_slot(&mut writer);
    drop(writer);
    let mut viewer = nested_starter(&dir.0, "viewer");
    assert!(pump_until(&mut viewer, 0.0, |c| c.vm().crash_recovery.open));
    let old = Studio::probe_recovery_points(&slot).pop().unwrap();
    let manifest = fs::read(&old.journal_path).unwrap();
    let snapshot = fs::read(&old.checkpoint_path).unwrap();
    let mut replaced = snapshot.clone();
    replaced[0] ^= 1;
    fs::write(&old.checkpoint_path, &replaced).unwrap();

    assert!(viewer.discard_crash_recovery(&slot).is_err());
    assert_eq!(fs::read(&old.journal_path).unwrap(), manifest);
    assert_eq!(fs::read(&old.checkpoint_path).unwrap(), replaced);
    assert_eq!(fs::read_dir(slot.parent().unwrap()).unwrap().count(), 1);

    fs::write(&old.checkpoint_path, snapshot).unwrap();
    viewer.discard_crash_recovery(&slot).unwrap();
    assert!(!slot.exists());
    assert_eq!(fs::read_dir(slot.parent().unwrap()).unwrap().count(), 0);
}

#[test]
fn q7_replayed_discard_cannot_clear_an_unowned_point_of_the_same_project() {
    let dir = TempDir::new("discard-replayed");
    let (mut app, folder) = open_crashed(&dir);
    let mut now = 1.0;
    click(&mut app, ID_RECOVERY_DISCARD, &mut now);
    assert_eq!(Studio::probe_recovery(&folder), RecoveryProbe::None);
    let mut later = Project::new();
    later.add_track("Newer idea").unwrap();
    let point = Studio::write_recovery_checkpoint_to(&folder, &later, 8).unwrap();

    assert!(
        app.controller_mut()
            .discard_crash_recovery(&folder)
            .is_err(),
        "a replayed discard retired an unseen checkpoint"
    );
    assert_eq!(Studio::probe_recovery_points(&folder), [point]);
    app.controller_mut()
        .recover_session_from_journal(&folder)
        .unwrap();
    assert!(has_track(app.studio(), "Newer idea"));
    app.controller_mut()
        .discard_crash_recovery(&folder)
        .unwrap();
    assert_eq!(Studio::probe_recovery(&folder), RecoveryProbe::None);
}

#[test]
fn q7_starter_discard_requires_the_exact_offer_but_direct_recovery_still_works() {
    use purloom_app::studio::recovery::next_unsaved_recovery_slot;

    let dir = TempDir::new("starter-unoffered");
    let mut writer = nested_starter(&dir.0, "writer");
    add_track(&mut writer, "Offered track");
    let offered = wait_for_slot(&mut writer);
    drop(writer);
    let mut viewer = nested_starter(&dir.0, "viewer");
    assert!(pump_until(&mut viewer, 0.0, |c| c.vm().crash_recovery.open));
    assert_eq!(Path::new(&viewer.vm().crash_recovery.project_path), offered);
    let other = next_unsaved_recovery_slot(offered.parent().unwrap());
    let mut project = Project::new();
    project.add_track("Other track").unwrap();
    let point = Studio::write_recovery_checkpoint_to(&other, &project, 12).unwrap();
    let manifest = fs::read(&point.journal_path).unwrap();

    assert!(
        viewer.discard_crash_recovery(&other).is_err(),
        "discard accepted a slot that was never offered"
    );
    assert_eq!(fs::read(&point.journal_path).unwrap(), manifest);
    viewer.discard_crash_recovery(&offered).unwrap();
    assert!(!offered.exists());
    assert!(
        viewer.discard_crash_recovery(&other).is_err(),
        "discard accepted a slot without an offer"
    );
    assert_eq!(fs::read(&point.journal_path).unwrap(), manifest);
    viewer.recover_session_from_journal(&other).unwrap();
    assert!(has_track(viewer.studio(), "Other track"));
    assert!(!has_track(viewer.studio(), "Offered track"));
}

#[test]
fn q7_damaged_audio_is_not_marked_as_restored_or_discarded() {
    let dir = TempDir::new("starter-bad-audio");
    let mut ctrl = nested_starter(&dir.0, "old");
    let mut take =
        purloom_audio_io::RecordingWav::create(ctrl.studio().folder().unwrap(), RATE, 1).unwrap();
    take.write_frames(&[0.125; 2048]).unwrap();
    let wav = take
        .finish()
        .unwrap()
        .publish(ctrl.studio().project())
        .unwrap()
        .keep();
    assert!(ctrl.studio_mut().commit(wav.add_asset()).changed);
    let slot = wait_for_slot(&mut ctrl);
    drop(ctrl);
    let backup = recovery_dir_for(&slot)
        .join("assets")
        .join(&wav.content_hash);
    assert_eq!(hash_file(&backup).unwrap(), wav.content_hash);
    fs::write(&backup, b"changed").unwrap();
    let mut fresh = nested_starter(&dir.0, "fresh");
    let generation = fresh.studio().generation();
    assert!(fresh.recover_session_from_journal(&slot).is_err());
    assert_eq!(fresh.studio().generation(), generation);
    assert!(!fresh
        .studio()
        .folder()
        .unwrap()
        .join(&wav.rel_path)
        .exists());
    assert!(recovery_dir_for(&slot)
        .join(RECOVERY_JOURNAL_FILE)
        .is_file());
}

#[test]
fn q7_recovery_keeps_a_conflicting_starter_wav_and_retries_without_partial_media() {
    use purloom_audio_io::{encode_wav, Dither, OutputFormat};
    let dir = TempDir::new("starter-collision");
    let mut fresh = nested_starter(&dir.0, "fresh");
    let starter = fresh.studio().folder().unwrap().to_owned();
    let seeded = fresh
        .studio()
        .project()
        .assets()
        .values()
        .next()
        .unwrap()
        .clone();
    let folder = project_folder(&dir, "prior");
    let mut first = controller(&folder, true);
    first.enable_unsaved_recovery_in(dir.0.join("unsaved-recovery"));
    let mut hashes = Vec::new();
    for (name, amplitude) in [("media/take.wav", 0.375), (&seeded.rel_path, -0.25)] {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            encode_wav(
                &[amplitude; 4096],
                1,
                RATE,
                OutputFormat::Float32,
                Dither::None,
            )
            .unwrap(),
        )
        .unwrap();
        let hash = hash_file(&path).unwrap();
        assert!(
            first
                .studio_mut()
                .commit(Command::AddAsset {
                    rel_path: name.to_owned(),
                    content_hash: hash.clone(),
                    channels: 1,
                    sample_rate: RATE,
                    frames: 4096,
                })
                .changed
        );
        hashes.push(hash);
    }
    let slot = wait_for_slot(&mut first);
    drop(first);
    fs::remove_dir_all(folder).unwrap();
    let backup = recovery_dir_for(&slot).join("assets").join(&hashes[1]);
    let original = fs::read(&backup).unwrap();
    fs::write(&backup, b"damaged").unwrap();
    assert!(fresh.recover_session_from_journal(&slot).is_err());
    assert_eq!(fresh.studio().folder(), Some(starter.as_path()));
    assert!(!starter.join("media/take.wav").exists());
    assert_eq!(fs::read_dir(dir.0.join("fresh")).unwrap().count(), 1);
    fs::write(&backup, original).unwrap();
    fresh.recover_session_from_journal(&slot).unwrap();
    let restored = fresh.studio().folder().unwrap();
    assert_ne!(restored, starter);
    assert_eq!(
        hash_file(&restored.join("media/take.wav")).unwrap(),
        hashes[0]
    );
    assert_eq!(
        hash_file(&restored.join(&seeded.rel_path)).unwrap(),
        hashes[1]
    );
    assert_eq!(
        hash_file(&starter.join(&seeded.rel_path)).unwrap(),
        seeded.content_hash
    );
}

#[test]
fn q7_a_failed_repeated_revision_does_not_replace_the_last_committed_snapshot() {
    let dir = TempDir::new("starter-reused-revision");
    let slot = purloom_app::studio::recovery::next_unsaved_recovery_slot(&dir.0);
    let mut project = Project::new();
    project.add_track("Committed").unwrap();
    let info = Studio::write_recovery_checkpoint_to(&slot, &project, 2).unwrap();
    let saved_manifest = dir.0.join("original.json");
    fs::rename(&info.journal_path, &saved_manifest).unwrap();
    fs::create_dir(&info.journal_path).unwrap();
    project.add_track("Uncommitted").unwrap();
    assert!(Studio::write_recovery_checkpoint_to(&slot, &project, 2).is_err());
    fs::remove_dir(&info.journal_path).unwrap();
    fs::rename(saved_manifest, &info.journal_path).unwrap();
    let recovered = Studio::recover_from_journal(&slot).unwrap();
    assert_eq!(recovered.project.tracks().len(), 1);
    assert_eq!(recovered.project.tracks()[0].name, "Committed");
}

#[test]
fn q7_a_failed_first_lease_can_retry_after_an_empty_slot_is_left_behind() {
    let dir = TempDir::new("starter-lock-retry");
    let folder = project_folder(&dir, "source");
    let mut ctrl = controller(&folder, true);
    ctrl.enable_unsaved_recovery_in(dir.0.join("unsaved-recovery"));
    let slot = ctrl.studio().recovery_folder_override().unwrap().to_owned();
    let blocked = slot.join(".purloom-session.lock");
    fs::create_dir_all(&blocked).unwrap();
    add_track(&mut ctrl, "Retry");
    assert!(ctrl.write_recovery_checkpoint_now().is_err());
    fs::remove_dir(&blocked).unwrap();
    ctrl.write_recovery_checkpoint_now().unwrap();
    assert_eq!(
        checkpoint_revision(&ctrl, &slot),
        Some(ctrl.studio().revision())
    );
}

#[test]
fn recovery_other_window_closing_or_saving_as_keeps_the_editors_checkpoint() {
    let dir = TempDir::new("two-windows");
    let folder = project_folder(&dir, "song");
    let mut editor = controller(&folder, true);
    let mut viewer = controller(&folder, true);
    let mut copy = controller(&folder, true);
    for window in [&mut viewer, &mut copy] {
        pump_for(window, 0.0, SETTLE);
        assert!(!window.vm().crash_recovery.open);
    }
    add_track(&mut editor, "Take A");
    assert!(pump_until(&mut editor, 1.0, |c| checkpoint_revision(
        c, &folder
    )
    .is_some()));
    viewer.dispatch_actions(&[V2Action::CloseWindow]);
    assert!(viewer.should_close());
    assert!(checkpoint_revision(&editor, &folder).is_some());
    copy.studio_mut().save_as(dir.0.join("copy")).unwrap();
    let snapshot = Studio::recover_from_journal(&folder).unwrap();
    assert!(snapshot.project.tracks().iter().any(|t| t.name == "Take A"));
}

#[test]
fn recovery_late_offer_cannot_replace_edits_made_after_startup() {
    let dir = TempDir::new("late-offer");
    let folder = folder_with_dirty_journal(&dir, "song");
    let mut ctrl = controller(&folder, true);
    add_track(&mut ctrl, "New work");
    assert!(pump_until(&mut ctrl, 0.0, |c| c.vm().crash_recovery.open));
    ctrl.dispatch_actions(&[V2Action::RecoverLastSession]);
    assert!(has_track(ctrl.studio(), "New work"));
    assert!(!has_track(ctrl.studio(), "Recovered Pad"));
    assert_eq!(checkpoint_revision(&ctrl, &folder), Some(7));
    ctrl.dispatch_actions(&[V2Action::Undo]);
    assert!(!has_track(ctrl.studio(), "New work"));
}

fn defer_recovery_offer(app: &mut V2HeadlessApp) {
    assert!(app.vm().crash_recovery.open);
    app.tick(
        1280,
        720,
        1.0,
        0.016,
        &[InputEvent::Key {
            key: purloom_ui_core::Key::Escape,
            mods: Modifiers::default(),
        }],
        1.0,
    );
    assert!(!app.vm().crash_recovery.open);
}

#[test]
fn recovery_escape_then_edit_does_not_overwrite_the_pending_offer() {
    let dir = TempDir::new("defer-offer");
    let (mut app, folder) = open_crashed(&dir);
    let offered = Studio::probe_recovery_points(&folder).pop().unwrap();
    let manifest = fs::read(&offered.journal_path).unwrap();
    defer_recovery_offer(&mut app);
    add_track(app.controller_mut(), "Fresh work");
    pump_for(app.controller_mut(), 120.0, SETTLE);
    assert_eq!(fs::read(&offered.journal_path).unwrap(), manifest);
    let original = Studio::recover_from_journal_at(&offered.journal_path).unwrap();
    assert_eq!(original.info.revision, 7);
    assert_eq!(original.info, offered);
}

#[test]
fn recovery_escape_keeps_the_offer_and_checkpoints_new_edits_separately() {
    let dir = TempDir::new("deferred-edit");
    let (mut app, folder) = open_crashed(&dir);
    app.controller_mut()
        .set_settings_runtime(runtime(true, true));
    let offered = Studio::probe_recovery_points(&folder).pop().unwrap();
    let manifest = fs::read(&offered.journal_path).unwrap();
    defer_recovery_offer(&mut app);
    pump_for(app.controller_mut(), 120.0, SETTLE);
    assert_eq!(Studio::probe_recovery_points(&folder), [offered.clone()]);

    add_track(app.controller_mut(), "Fresh work");
    assert!(
        pump_until(app.controller_mut(), 240.0, |_| {
            Studio::probe_recovery_points(&folder).len() == 2
        }),
        "deferring a recovery offer left subsequent edits unprotected"
    );
    let points = Studio::probe_recovery_points(&folder);
    assert!(points.contains(&offered));
    let fresh = points.iter().find(|p| **p != offered).unwrap();
    assert_eq!(tracks_at(&fresh.journal_path), ["Fresh work"]);
    assert_eq!(tracks_at(&offered.journal_path), ["Recovered Pad"]);

    app.dispatch_actions(&[V2Action::Save]);
    assert!(app_until(&mut app, |app| !app.studio().is_dirty()));
    assert_eq!(fs::read(&offered.journal_path).unwrap(), manifest);
    assert_eq!(Studio::probe_recovery_points(&folder), [offered]);
}

#[test]
fn recovery_escape_then_save_as_and_reopen_preserves_both_versions_and_audio() {
    use purloom_audio_io::{encode_wav, Dither, OutputFormat};

    let dir = TempDir::new("deferred-save-as");
    let (mut app, original) = open_crashed(&dir);
    app.controller_mut()
        .set_settings_runtime(runtime(true, true));
    let offered = Studio::probe_recovery_points(&original).pop().unwrap();
    let manifest = fs::read(&offered.journal_path).unwrap();
    defer_recovery_offer(&mut app);

    add_track(app.controller_mut(), "New mix");
    let source = dir.0.join("new.wav");
    fs::write(
        &source,
        encode_wav(&[0.25; 2048], 1, RATE, OutputFormat::Float32, Dither::None).unwrap(),
    )
    .unwrap();
    app.dispatch_actions(&[V2Action::ImportAudio {
        files: vec![source.clone()],
    }]);
    assert!(app_until(&mut app, |a| a.studio().project().assets().len() == 1));
    let asset = app
        .studio()
        .project()
        .assets()
        .values()
        .next()
        .unwrap()
        .clone();
    fs::remove_file(&source).unwrap();
    assert!(pump_until(app.controller_mut(), 121.0, |c| {
        Studio::probe_recovery_points(&original)
            .iter()
            .any(|p| *p != offered && p.revision == c.studio().revision())
    }));
    let saved = dir.0.join("saved");
    app.dispatch_actions(&[V2Action::SaveAs {
        folder: Some(saved.clone()),
    }]);
    assert_eq!(app.studio().folder(), Some(saved.as_path()));
    assert_eq!(Studio::probe_recovery_points(&original), [offered.clone()]);
    assert_eq!(fs::read(&offered.journal_path).unwrap(), manifest);

    app.dispatch_actions(&[V2Action::OpenProject {
        folder: Some(original.clone()),
    }]);
    assert!(app_until(&mut app, |a| a.vm().crash_recovery.open));
    assert_eq!(app.vm().crash_recovery.revision, offered.revision);
    app.dispatch_actions(&[V2Action::RecoverLastSession]);
    assert!(has_track(app.studio(), "Recovered Pad"));
    assert!(!has_track(app.studio(), "New mix"));
    assert!(app.studio().project().assets().is_empty());
    drop(app);

    let reopened = Studio::open_folder(&saved, Services::headless()).unwrap();
    assert!(has_track(&reopened, "New mix"));
    assert!(!has_track(&reopened, "Recovered Pad"));
    assert_eq!(reopened.project().assets().get(&asset.id), Some(&asset));
    assert_eq!(
        hash_file(&saved.join(asset.rel_path)).unwrap(),
        asset.content_hash
    );
}

#[test]
fn recovery_escape_preserves_a_manifest_that_became_unreadable() {
    let dir = TempDir::new("deferred-damaged");
    let (mut app, folder) = open_crashed(&dir);
    let offered = Studio::probe_recovery_points(&folder).pop().unwrap();
    let checkpoint = fs::read(&offered.checkpoint_path).unwrap();
    let damaged = b"{";
    fs::write(&offered.journal_path, damaged).unwrap();
    defer_recovery_offer(&mut app);
    add_track(app.controller_mut(), "After damage");
    assert!(pump_until(app.controller_mut(), 120.0, |_| {
        !Studio::probe_recovery_points(&folder).is_empty()
    }));
    assert_eq!(fs::read(&offered.journal_path).unwrap(), damaged);
    assert_eq!(fs::read(&offered.checkpoint_path).unwrap(), checkpoint);
    let fresh = Studio::probe_recovery_points(&folder).pop().unwrap();
    assert_ne!(fresh.journal_path, offered.journal_path);
    assert_eq!(tracks_at(&fresh.journal_path), ["After damage"]);
}

#[test]
fn recovery_escape_keeps_the_original_snapshot_if_the_manifest_moves_after_save() {
    let dir = TempDir::new("deferred-moved");
    let (mut app, folder) = open_crashed(&dir);
    let offered = Studio::probe_recovery_points(&folder).pop().unwrap();
    defer_recovery_offer(&mut app);
    add_track(app.controller_mut(), "Saved");
    checkpoint_window(app.controller_mut(), &folder);
    app.dispatch_actions(&[V2Action::Save]);
    assert!(app_until(&mut app, |app| !app.studio().is_dirty()));

    let moved = dir.0.join("held.json");
    fs::rename(&offered.journal_path, &moved).unwrap();
    add_track(app.controller_mut(), "After save");
    assert!(pump_until(app.controller_mut(), 120.0, |_| {
        !Studio::probe_recovery_points(&folder).is_empty()
    }));
    drop(app);
    assert!(!offered.journal_path.exists());
    fs::rename(moved, &offered.journal_path).unwrap();
    let points = Studio::probe_recovery_points(&folder);
    assert_eq!(points.len(), 2);
    assert!(points.contains(&offered));
    let fresh = points.iter().find(|p| **p != offered).unwrap();
    assert_eq!(tracks_at(&fresh.journal_path), ["Saved", "After save"]);
    assert_eq!(tracks_at(&offered.journal_path), ["Recovered Pad"]);
}

// Two windows can edit one project at the same time. Each window keeps its own
// recovery point, and nothing one window does to its own point may discard the other's.

fn checkpoint_window(ctrl: &mut V2Controller, folder: &Path) {
    let before = Studio::probe_recovery_points(folder).len();
    assert!(
        pump_until(ctrl, 1.0, |_| {
            Studio::probe_recovery_points(folder).len() > before
        }),
        "the window never wrote its own recovery point: {:?}",
        ctrl.notices()
    );
}

fn opened_editor() -> (TempDir, PathBuf, V2Controller) {
    let dir = TempDir::new("two-editor-setup");
    let folder = project_folder(&dir, "song");
    let mut first = controller(&folder, true);
    pump_for(&mut first, 0.0, SETTLE);
    assert!(!first.vm().crash_recovery.open);
    (dir, folder, first)
}

fn tracks_at(journal_path: &Path) -> Vec<String> {
    Studio::recover_from_journal_at(journal_path)
        .expect("a recovery point that probe listed could not be loaded")
        .project
        .tracks()
        .iter()
        .map(|track| track.name.clone())
        .collect()
}

#[test]
fn two_windows_editing_one_project_keep_one_recovery_point_each() {
    let (_dir, folder, mut first) = opened_editor();
    let mut second = controller(&folder, true);
    pump_for(&mut second, 0.0, SETTLE);
    assert_eq!(Studio::probe_recovery_points(&folder).len(), 0);

    add_track(&mut first, "First window");
    checkpoint_window(&mut first, &folder);
    add_track(&mut second, "Second window");
    checkpoint_window(&mut second, &folder);

    let points = Studio::probe_recovery_points(&folder);
    assert_eq!(
        points.len(),
        2,
        "one window replaced the other's recovery point"
    );
    let mut recovered: Vec<Vec<String>> = points
        .iter()
        .map(|info| tracks_at(&info.journal_path))
        .collect();
    recovered.sort();
    assert_eq!(
        recovered,
        vec![
            vec!["First window".to_owned()],
            vec!["Second window".to_owned()]
        ],
        "each window's recovery point must hold that window's own edits"
    );
}

#[test]
fn saving_in_one_window_keeps_the_other_windows_recovery_point() {
    let (_dir, folder, mut saver) = opened_editor();
    let mut editor = controller(&folder, true);
    pump_for(&mut editor, 0.0, SETTLE);

    add_track(&mut editor, "Editor take");
    checkpoint_window(&mut editor, &folder);
    add_track(&mut saver, "Saved take");
    checkpoint_window(&mut saver, &folder);

    saver.dispatch_actions(&[V2Action::Save]);
    assert!(
        pump_until(&mut saver, 1.0, |ctrl| !ctrl.studio().is_dirty()),
        "the save never finished"
    );

    let points = Studio::probe_recovery_points(&folder);
    assert_eq!(
        points.len(),
        1,
        "saving in one window discarded another window's recovery point"
    );
    let tracks = tracks_at(&points[0].journal_path);
    assert!(tracks.iter().any(|name| name == "Editor take"));
    assert!(
        !tracks.iter().any(|name| name == "Saved take"),
        "saving must clear the saved window's own point: {tracks:?}"
    );
}

#[test]
fn closing_one_window_keeps_the_other_windows_recovery_point() {
    let (_dir, folder, mut closer) = opened_editor();
    let mut editor = controller(&folder, true);
    pump_for(&mut editor, 0.0, SETTLE);

    add_track(&mut editor, "Editor take");
    checkpoint_window(&mut editor, &folder);
    add_track(&mut closer, "Closed take");
    checkpoint_window(&mut closer, &folder);

    closer.set_unsaved_choice(Choice::Discard);
    closer.dispatch_actions(&[V2Action::CloseWindow]);
    assert!(closer.should_close());

    let points = Studio::probe_recovery_points(&folder);
    assert_eq!(
        points.len(),
        1,
        "closing one window discarded another window's recovery point"
    );
    let tracks = tracks_at(&points[0].journal_path);
    assert!(tracks.iter().any(|name| name == "Editor take"));
    assert!(
        !tracks.iter().any(|name| name == "Closed take"),
        "a clean shutdown must clear that window's own point: {tracks:?}"
    );
}

#[test]
fn crashed_windows_can_be_recovered_one_after_the_other() {
    let (_dir, folder, mut first) = opened_editor();
    let mut second = controller(&folder, true);
    pump_for(&mut second, 0.0, SETTLE);
    add_track(&mut first, "First window");
    checkpoint_window(&mut first, &folder);
    add_track(&mut second, "Second window");
    checkpoint_window(&mut second, &folder);
    assert_eq!(Studio::probe_recovery_points(&folder).len(), 2);
    drop(first);
    drop(second);

    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    assert!(
        app_until(&mut app, |app| app.vm().crash_recovery.open),
        "the crash left no recovery point to offer"
    );
    app.dispatch_actions(&[V2Action::RecoverLastSession]);
    let recovered_here = ["First window", "Second window"]
        .into_iter()
        .find(|name| has_track(app.studio(), name))
        .expect("the recovery brought back neither window's edit")
        .to_owned();
    assert_eq!(
        app.studio().project().tracks().len(),
        1,
        "the recovery mixed the two windows' edits"
    );
    app.dispatch_actions(&[V2Action::Save]);
    assert!(app_until(&mut app, |app| !app.studio().is_dirty()));
    assert_eq!(Studio::probe_recovery_points(&folder).len(), 1);
    drop(app);

    let remaining = ["First window", "Second window"]
        .into_iter()
        .find(|name| *name != recovered_here)
        .unwrap();
    let mut next = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    assert!(
        app_until(&mut next, |app| app.vm().crash_recovery.open),
        "the other window's recovery point was not offered after the first recovery"
    );
    next.dispatch_actions(&[V2Action::RecoverLastSession]);
    assert!(
        has_track(next.studio(), remaining),
        "the second recovery did not bring back {remaining:?}"
    );
}

#[test]
fn a_crashed_window_keeps_its_recovery_point_while_the_other_keeps_working() {
    let (_dir, folder, mut crashed) = opened_editor();
    let mut other = controller(&folder, true);
    pump_for(&mut other, 0.0, SETTLE);
    add_track(&mut crashed, "Crashed take");
    checkpoint_window(&mut crashed, &folder);
    add_track(&mut other, "Other take");
    checkpoint_window(&mut other, &folder);
    drop(crashed);

    add_track(&mut other, "Later take");
    let revision = other.studio().revision();
    assert!(
        pump_until(&mut other, 62.0, |_| {
            Studio::probe_recovery_points(&folder)
                .iter()
                .any(|info| info.revision >= revision)
        }),
        "the surviving window never wrote another checkpoint: {:?}",
        other.notices()
    );
    other.dispatch_actions(&[V2Action::Save]);
    assert!(
        pump_until(&mut other, 1.0, |ctrl| !ctrl.studio().is_dirty()),
        "the save never finished"
    );

    let keeps_crashed = Studio::probe_recovery_points(&folder)
        .into_iter()
        .filter_map(|info| Studio::recover_from_journal_at(&info.journal_path).ok())
        .any(|recovered| {
            recovered
                .project
                .tracks()
                .iter()
                .any(|track| track.name == "Crashed take")
        });
    assert!(
        keeps_crashed,
        "the surviving window overwrote or cleared the crashed window's recovery point"
    );
}

#[test]
fn discarding_one_crashed_window_keeps_the_other_recovery_point() {
    let (_dir, folder, mut first) = opened_editor();
    let mut second = controller(&folder, true);
    pump_for(&mut second, 0.0, SETTLE);
    add_track(&mut first, "First window");
    checkpoint_window(&mut first, &folder);
    add_track(&mut second, "Second window");
    checkpoint_window(&mut second, &folder);
    drop(first);
    drop(second);

    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    assert!(app_until(&mut app, |app| app.vm().crash_recovery.open));
    let mut now = 1.0;
    click(&mut app, ID_RECOVERY_DISCARD, &mut now);

    let points = Studio::probe_recovery_points(&folder);
    assert_eq!(
        points.len(),
        1,
        "discarding one window's point discarded the other window's point too"
    );
    let tracks = tracks_at(&points[0].journal_path);
    assert_eq!(tracks.len(), 1, "{tracks:?}");
    assert!(
        tracks[0] == "First window" || tracks[0] == "Second window",
        "{tracks:?}"
    );
}

#[test]
fn recovering_brings_back_the_offered_point_not_a_live_windows_edits() {
    let (_dir, folder, mut crashed) = opened_editor();
    let mut live = controller(&folder, true);
    pump_for(&mut live, 0.0, SETTLE);
    add_track(&mut crashed, "Crashed take");
    checkpoint_window(&mut crashed, &folder);
    add_track(&mut live, "Live take");
    checkpoint_window(&mut live, &folder);
    drop(crashed);

    let mut app = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    assert!(
        app_until(&mut app, |app| app.vm().crash_recovery.open),
        "the crashed window's point was not offered"
    );
    app.dispatch_actions(&[V2Action::RecoverLastSession]);

    assert!(
        has_track(app.studio(), "Crashed take"),
        "the recovery did not bring back the offered point"
    );
    assert!(
        !has_track(app.studio(), "Live take"),
        "the recovery took a running window's in-progress edits"
    );
}

#[test]
fn discarding_a_point_that_changed_since_the_prompt_keeps_every_point() {
    let dir = TempDir::new("discard-changed");
    let (mut app, crashed) = open_crashed(&dir);
    let offered = app.vm().crash_recovery.revision;
    Studio::write_recovery_checkpoint_to(&crashed, &Project::new(), offered + 92).unwrap();

    let _ = app.take_notices();
    let mut now = 1.0;
    click(&mut app, ID_RECOVERY_DISCARD, &mut now);

    let notices = app.take_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].starts_with("丢弃失败："), "{notices:?}");
    match Studio::probe_recovery(&crashed) {
        RecoveryProbe::Available(info) => assert_eq!(info.revision, offered + 92),
        other => panic!("the changed point was cleared: {other:?}"),
    }
}

#[test]
fn retiring_window_checkpoints_preserves_unrelated_files() {
    let (_dir, folder, mut first) = opened_editor();
    let mut second = controller(&folder, true);
    pump_for(&mut second, 0.0, SETTLE);
    add_track(&mut first, "First edit");
    checkpoint_window(&mut first, &folder);
    add_track(&mut second, "Second edit");
    checkpoint_window(&mut second, &folder);
    let points = Studio::probe_recovery_points(&folder);
    assert_eq!(points.len(), 2);
    let mut retained = Vec::new();
    for point in &points {
        let scope = point.journal_path.parent().unwrap();
        fs::create_dir(scope.join("notes")).unwrap();
        for name in ["take.wav", "notes/lyrics.txt"] {
            let path = scope.join(name);
            fs::write(&path, b"retain").unwrap();
            retained.push(path);
        }
    }
    for window in [&mut second, &mut first] {
        window.dispatch_actions(&[V2Action::Save]);
        assert!(pump_until(window, 1.0, |ctrl| !ctrl.studio().is_dirty()));
    }
    assert!(Studio::probe_recovery_points(&folder).is_empty());
    for path in retained {
        assert_eq!(fs::read(&path).unwrap_or_default(), b"retain", "{path:?}");
    }
}

#[test]
fn saving_after_a_queued_checkpoint_leaves_no_stale_recovery_point() {
    let dir = TempDir::new("checkpoint-then-save");
    let folder = project_folder(&dir, "song");
    let (mut ctrl, turnstile, _release) = held_worker_after_a_first_checkpoint(&folder);
    add_track(&mut ctrl, "Second edit");
    assert!(ctrl.studio_mut().checkpoint_if_due(61.0, 60.0));
    ctrl.studio_mut().request(Request::Save);
    assert!(ctrl.studio().jobs().saving);
    turnstile.release();
    assert!(pump_until(&mut ctrl, 62.0, |ctrl| !ctrl
        .studio()
        .is_dirty()));
    drop(ctrl);
    assert!(Studio::probe_recovery_points(&folder).is_empty());
    let reopened = Studio::open_folder(&folder, Services::headless()).unwrap();
    assert!(has_track(&reopened, "Second edit"));
}

#[test]
fn only_one_window_can_resume_an_offered_checkpoint_without_rewriting_it() {
    let dir = TempDir::new("two-recovery-prompts");
    let (mut owner, folder) = open_crashed(&dir);
    let mut other = V2HeadlessApp::open_folder(&folder, Services::headless()).unwrap();
    assert!(app_until(&mut other, |app| app.vm().crash_recovery.open));
    let before = Studio::probe_recovery_points(&folder);
    assert_eq!(before.len(), 1);
    owner.dispatch_actions(&[V2Action::RecoverLastSession]);
    assert!(has_track(owner.studio(), "Recovered Pad"));
    assert_eq!(Studio::probe_recovery_points(&folder), before);
    other.dispatch_actions(&[V2Action::RecoverLastSession]);
    assert!(!has_track(other.studio(), "Recovered Pad"));
    assert!(!other.studio().is_dirty());
    assert_eq!(Studio::probe_recovery_points(&folder), before);
    assert!(owner.studio().is_dirty());
}

#[test]
fn a_window_cannot_discard_another_projects_unoffered_checkpoint() {
    let (dir, _, mut app) = opened_editor();
    let other = folder_with_dirty_journal(&dir, "other");
    let before = Studio::probe_recovery_points(&other);
    assert_eq!(before.len(), 1);
    assert!(app.discard_crash_recovery(&other).is_err());
    assert_eq!(Studio::probe_recovery_points(&other), before);
}
