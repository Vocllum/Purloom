mod editor_common;
mod studio_port;
mod workbench_common;

use std::cell::RefCell;
use std::rc::Rc;

use editor_common as ec;
use purloom_app::studio::{Services, Studio};
use purloom_app::{open_content, parse_window_args, Content};
use purloom_app::{AppAction as A, Applied, PlaybackState as S, Workbench};
use purloom_core::{ClipId, Command, LoopRange, Project, Tick};
use purloom_gfx::Rect;
use purloom_ui::views::{ArrangementAction as Act, ClipEdge, ControlPhase, DragPhase, LoopGrab};
use purloom_ui::{Event, Key, Modifiers, TextSystem, Ui};
use studio_port::{act, attached, clip, key, open, scene, Call, Handle, Recorder, NOT_ATTACHED};

fn range(start: i64, end: i64) -> LoopRange {
    let (start, end) = (Tick(start), Tick(end));
    LoopRange { start, end }
}

fn pull(grab: LoopGrab, phase: DragPhase, ticks: (f64, f64)) -> Act {
    Act::Loop {
        grab,
        phase,
        from_tick: ticks.0,
        to_tick: ticks.1,
        modifiers: ec::NONE,
    }
}

fn draw_loop(studio: &mut Studio, ticks: (f64, f64)) -> Applied {
    let phases = [DragPhase::Begin, DragPhase::Update, DragPhase::End];
    let mut last = Applied::default();
    for phase in phases {
        last = act(studio, pull(LoopGrab::New, phase, ticks));
    }
    last
}

#[test]
fn attaching_sends_the_current_project_and_the_loop_once() {
    let (mut studio, handle) = (open(Services::headless()), Handle::new());
    studio.attach_playback(Box::new(Recorder(handle.clone())));
    let sent = vec![Call::Changed(studio.project().snapshot()), Call::Loop(None)];
    assert_eq!(handle.take(), sent);
    assert!(handle.take().is_empty());
    let mut empty = Studio::empty(Services::headless());
    empty.attach_playback(Box::new(Recorder(handle.clone())));
    assert_eq!(
        handle.take(),
        [Call::Changed(Project::new()), Call::Loop(None)]
    );
}

#[test]
fn a_factory_in_the_services_makes_the_port_for_the_folder_and_the_project() {
    let (handle, seen) = (Handle::new(), Rc::new(RefCell::new(Vec::new())));
    let (port, log) = (Recorder(handle.clone()), Rc::clone(&seen));
    let mut port = Some(port);
    let mut services = Services::headless();
    services.playback = Some(Box::new(move |folder, project| {
        log.borrow_mut()
            .push((folder.to_path_buf(), project.snapshot()));
        Box::new(port.take().unwrap())
    }));
    let studio = open(services);
    assert_eq!(seen.borrow().as_slice(), [("folder".into(), scene())]);
    assert_eq!(handle.take(), [Call::Loop(None)]);
    assert!(studio.can(A::PlayStop) && studio.can(A::StopOrHome));
}

#[test]
fn a_replaced_port_is_sent_the_project_and_the_loop_again_and_starts_with_a_fresh_cache() {
    let (mut studio, old) = attached();
    studio.commit(Command::SetLoopRange(Some(range(960, 1_920))));
    key(&mut studio, A::ToggleLoop);
    key(&mut studio, A::PlayStop);
    studio.poll(0.0);
    studio.restart_audio();
    assert!(studio.audio().is_some());
    old.take();
    let fresh = Handle::new();
    studio.attach_playback(Box::new(Recorder(fresh.clone())));
    let sent = [
        Call::Changed(studio.project().snapshot()),
        Call::Loop(Some(range(960, 1_920))),
    ];
    assert_eq!(fresh.take(), sent);
    assert!(studio.audio().is_none());
    assert_eq!(studio.poll(0.01).wake_at, None);
    assert_eq!(fresh.polls(), 1);
    key(&mut studio, A::PlayStop);
    assert_eq!(fresh.moves(), [Call::Play(Tick(0))]);
    assert!(old.take().is_empty());
}

type Run = Box<dyn Fn(&mut Studio) -> Applied>;

fn on(index: usize, make: impl Fn(ClipId) -> Act + 'static) -> Run {
    Box::new(move |studio| {
        let id = clip(studio, index);
        act(studio, make(id))
    })
}

fn keyed(action: A) -> Run {
    Box::new(move |studio| key(studio, action))
}

fn plain(make: impl Fn() -> Act + 'static) -> Run {
    Box::new(move |studio| act(studio, make()))
}

fn select(index: usize) -> Run {
    on(index, |id| ec::click(id, ec::NONE))
}

fn loose(tick: f64) -> Run {
    Box::new(move |studio| {
        studio.set_play_start(tick);
        Applied::default()
    })
}

#[test]
fn every_commit_reaches_the_port_once_and_nothing_else_does() {
    let (mut studio, handle) = attached();
    handle.take();
    let drag = |phase, at| on(0, move |id| ec::drag(id, phase, (at, 0), ec::NONE));
    let trim = |phase, at| {
        on(1, move |id| {
            ec::trim(id, ClipEdge::End, phase, at, ec::NONE)
        })
    };
    let new_loop = |phase| plain(move || pull(LoopGrab::New, phase, (960.0, 1_920.0)));
    let steps: Vec<(&str, Run, usize)> = vec![
        ("select", select(0), 0),
        (
            "scroll",
            plain(|| Act::ScrollTimeline { left_ticks: 300.0 }),
            0,
        ),
        ("rows", plain(|| Act::ScrollRows { top_px: 3.0 }), 0),
        ("zoom key", keyed(A::ZoomIn), 0),
        ("select all", keyed(A::SelectAll), 0),
        (
            "refused",
            Box::new(|s| s.commit(Command::RemoveClip { id: ClipId(9_999) })),
            0,
        ),
        ("drag begin", drag(DragPhase::Begin, 0.0), 0),
        ("drag update", drag(DragPhase::Update, 150.0), 0),
        ("drag end", drag(DragPhase::End, 150.0), 1),
        ("undo", Box::new(Studio::undo), 1),
        ("redo", Box::new(Studio::redo), 1),
        ("trim begin", trim(DragPhase::Begin, 2_400.0), 0),
        ("trim update", trim(DragPhase::Update, 2_200.0), 0),
        ("trim end", trim(DragPhase::End, 2_200.0), 1),
        ("pick the second", select(1), 0),
        ("play start", loose(2_100.0), 0),
        ("split", keyed(A::SplitAtPlayStart), 1),
        ("duplicate", keyed(A::DuplicateSelection), 1),
        ("delete", keyed(A::DeleteSelection), 1),
        ("add track", keyed(A::AddAudioTrack), 1),
        ("rename request", plain(|| Act::RenameTrack { track: 0 }), 0),
        (
            "rename",
            Box::new(|s| s.commit_rename("Lead".to_owned())),
            1,
        ),
        ("loop begin", new_loop(DragPhase::Begin), 0),
        ("loop update", new_loop(DragPhase::Update), 0),
        ("loop end", new_loop(DragPhase::End), 1),
        ("undo the loop", Box::new(Studio::undo), 1),
    ];
    for (label, run, expected) in steps {
        let applied = run(&mut studio);
        let calls = handle.moves();
        assert_eq!(applied.changed, expected == 1, "{label}: {applied:?}");
        let sent = if expected == 1 {
            vec![Call::Changed(studio.project().snapshot())]
        } else {
            Vec::new()
        };
        assert_eq!(calls, sent, "{label}");
    }
}

#[test]
fn a_mix_gesture_reaches_the_port_with_every_live_change() {
    let (mut studio, handle) = attached();
    handle.take();
    let gain = |gain, phase| Act::SetGain {
        track: 0,
        gain,
        phase,
    };
    let phases = [ControlPhase::Begin, ControlPhase::Update, ControlPhase::End];
    let mut total = 0;
    for (gain_value, phase) in [0.5, 0.6, 0.6].into_iter().zip(phases) {
        let applied = act(&mut studio, gain(gain_value, phase));
        let sent = handle.moves().len();
        assert_eq!(sent, usize::from(applied.changed), "{phase:?}");
        total += usize::from(applied.changed);
    }
    assert!(total >= 1);
    assert_eq!(studio.edits(), total as u64);
}

#[test]
fn the_loop_follows_the_switch_the_range_and_the_history_and_is_never_sent_twice() {
    let (mut studio, handle) = attached();
    handle.take();
    let (first, second) = (range(960, 1_920), range(1_920, 2_880));
    let changed = |studio: &Studio| Call::Changed(studio.project().snapshot());
    assert_eq!(key(&mut studio, A::ToggleLoop), Applied::default());
    assert!(studio.editor().loop_enabled() && handle.moves().is_empty());
    draw_loop(&mut studio, (960.0, 1_920.0));
    assert_eq!(handle.moves(), [changed(&studio), Call::Loop(Some(first))]);
    key(&mut studio, A::AddAudioTrack);
    assert_eq!(handle.moves(), [changed(&studio)]);
    key(&mut studio, A::ToggleLoop);
    assert_eq!(handle.moves(), [Call::Loop(None)]);
    key(&mut studio, A::ToggleLoop);
    assert_eq!(handle.moves(), [Call::Loop(Some(first))]);
    draw_loop(&mut studio, (1_920.0, 2_880.0));
    assert_eq!(handle.moves(), [changed(&studio), Call::Loop(Some(second))]);
    studio.undo();
    assert_eq!(handle.moves(), [changed(&studio), Call::Loop(Some(first))]);
    studio.redo();
    assert_eq!(handle.moves(), [changed(&studio), Call::Loop(Some(second))]);
    key(&mut studio, A::ToggleLoop);
    handle.take();
    studio.undo();
    assert_eq!(handle.moves(), [changed(&studio)]);
    studio.redo();
    assert_eq!(handle.moves(), [changed(&studio)]);
    key(&mut studio, A::ToggleLoop);
    handle.take();
    studio.commit(Command::SetLoopRange(None));
    assert_eq!(handle.moves(), [changed(&studio), Call::Loop(None)]);
    studio.commit(Command::SetLoopRange(Some(first)));
    assert_eq!(handle.moves(), [changed(&studio), Call::Loop(Some(first))]);
}

fn press(key: Key) -> Event {
    let modifiers = Modifiers::default();
    Event::Key {
        key,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn play_and_stop_follow_the_request_and_move_the_play_start() {
    let (mut studio, handle) = attached();
    handle.take();
    studio.set_play_start(1_000.0);
    assert_eq!(key(&mut studio, A::PlayStop), Applied::default());
    assert_eq!(handle.take(), [Call::Poll, Call::Play(Tick(1_000))]);
    handle.stop_at(4_321);
    assert_eq!(key(&mut studio, A::PlayStop), Applied::default());
    assert_eq!(handle.take(), [Call::Poll, Call::Stop]);
    assert_eq!(studio.editor().play_start(), Tick(4_321));
    assert_eq!(key(&mut studio, A::StopOrHome), Applied::default());
    assert_eq!(handle.take(), [Call::Poll, Call::Seek(Tick(0))]);
    assert_eq!(studio.editor().play_start(), Tick(0));
    key(&mut studio, A::PlayStop);
    assert_eq!(handle.moves(), [Call::Play(Tick(0))]);
    handle.stop_at(777);
    key(&mut studio, A::StopOrHome);
    assert_eq!(handle.moves(), [Call::Stop]);
    assert_eq!(studio.editor().play_start(), Tick(777));
    key(&mut studio, A::StopOrHome);
    assert_eq!(handle.moves(), [Call::Seek(Tick(0))]);
    assert_eq!(studio.editor().play_start(), Tick(0));
    assert_eq!((studio.edits(), studio.is_dirty()), (0, false));
}

#[test]
fn a_press_and_a_ruler_click_follow_the_request_and_not_the_flag_published_last() {
    let (mut studio, handle) = attached();
    handle.take();
    key(&mut studio, A::PlayStop);
    handle.edit(|status| status.playing = false);
    act(&mut studio, Act::SetPlayStart { tick: 500.0 });
    handle.stop_at(700);
    key(&mut studio, A::PlayStop);
    handle.edit(|status| status.playing = true);
    key(&mut studio, A::PlayStop);
    let (play, seek) = (Call::Play(Tick(0)), Call::Seek(Tick(500)));
    assert_eq!(
        handle.moves(),
        [play, seek, Call::Stop, Call::Play(Tick(700))]
    );
}

#[test]
fn the_transport_reaches_the_port_whatever_the_state_of_the_session() {
    let (mut studio, handle) = attached();
    let states = [
        S::Unavailable,
        S::Starting,
        S::Running,
        S::Rebuilding,
        S::Silent,
        S::Faulted,
        S::Failed,
    ];
    for state in states {
        handle.state(state);
        key(&mut studio, A::PlayStop);
        assert_eq!(
            handle.take(),
            [Call::Poll, Call::Play(Tick(0))],
            "{state:?}"
        );
        key(&mut studio, A::StopOrHome);
        assert_eq!(handle.take(), [Call::Poll, Call::Stop], "{state:?}");
        key(&mut studio, A::StopOrHome);
        assert_eq!(
            handle.take(),
            [Call::Poll, Call::Seek(Tick(0))],
            "{state:?}"
        );
    }
}

#[test]
fn an_explicit_restart_is_its_own_call_and_the_presses_around_it_stay_poll_and_play() {
    let (mut studio, handle) = attached();
    assert!(studio.can_restart_audio());
    for state in [S::Unavailable, S::Silent, S::Faulted, S::Failed] {
        handle.state(state);
        key(&mut studio, A::PlayStop);
        assert_eq!(
            handle.take(),
            [Call::Poll, Call::Play(Tick(0))],
            "{state:?}"
        );
        studio.take_events();
        let (edits, dirty) = (studio.edits(), studio.is_dirty());
        assert_eq!(studio.restart_audio(), Applied::default(), "{state:?}");
        assert_eq!(handle.take(), [Call::Restart], "{state:?}");
        assert_eq!((studio.edits(), studio.is_dirty()), (edits, dirty));
        assert!(studio.take_events().is_empty(), "{state:?}");
        key(&mut studio, A::StopOrHome);
        assert_eq!(handle.take(), [Call::Poll, Call::Stop], "{state:?}");
        assert_eq!(studio.restart_audio(), Applied::default(), "{state:?}");
        assert_eq!(handle.take(), [Call::Restart], "{state:?}");
        key(&mut studio, A::PlayStop);
        assert_eq!(
            handle.take(),
            [Call::Poll, Call::Play(Tick(0))],
            "{state:?}"
        );
        key(&mut studio, A::StopOrHome);
        assert_eq!(handle.take(), [Call::Poll, Call::Stop], "{state:?}");
    }
}

#[test]
fn a_restart_without_a_port_or_a_project_is_refused_by_name_and_sends_nothing() {
    let mut portless = open(Services::headless());
    assert!(!portless.can_restart_audio());
    let answer = Applied {
        message: Some(NOT_ATTACHED.to_owned()),
        ..Applied::default()
    };
    assert_eq!(portless.restart_audio(), answer);
    assert!(!portless.wants_frame() && portless.take_events().is_empty());

    let (mut empty, handle) = (Studio::empty(Services::headless()), Handle::new());
    empty.attach_playback(Box::new(Recorder(handle.clone())));
    handle.take();
    assert!(!empty.can_restart_audio());
    let refused = Applied {
        message: Some("no project is open".to_owned()),
        ..Applied::default()
    };
    assert_eq!(empty.restart_audio(), refused);
    assert!(handle.take().is_empty());
}

#[test]
fn a_stop_tick_outside_the_range_is_clamped_into_it() {
    let (mut studio, handle) = attached();
    for (stopped, expected) in [(i64::MAX, 1_i64 << 53), (i64::MIN, 0), (-5, 0), (42, 42)] {
        key(&mut studio, A::PlayStop);
        handle.stop_at(stopped);
        key(&mut studio, A::PlayStop);
        assert_eq!(studio.editor().play_start(), Tick(expected), "{stopped}");
    }
}

#[test]
fn a_ruler_click_seeks_only_while_playing_and_a_selection_moves_the_marker_alone() {
    let (mut studio, handle) = attached();
    handle.take();
    act(&mut studio, Act::SetPlayStart { tick: 777.0 });
    assert_eq!(studio.editor().play_start(), Tick(777));
    assert!(handle.take().is_empty());
    key(&mut studio, A::PlayStop);
    assert_eq!(handle.moves(), [Call::Play(Tick(777))]);
    act(&mut studio, Act::SetPlayStart { tick: 1_500.4 });
    assert_eq!(handle.take(), [Call::Seek(Tick(1_500))]);
    let second = clip(&studio, 1);
    act(&mut studio, ec::click(second, ec::NONE));
    assert_eq!(studio.editor().play_start(), Tick(1_920));
    assert!(handle.take().is_empty());
    key(&mut studio, A::SelectTrackAbove);
    assert_eq!(studio.editor().play_start(), Tick(960));
    assert!(handle.take().is_empty());
    for (tick, expected) in [(f64::NAN, 0), (f64::INFINITY, 1_i64 << 53), (-9.0, 0)] {
        act(&mut studio, Act::SetPlayStart { tick });
        assert_eq!(handle.take(), [Call::Seek(Tick(expected))], "{tick}");
    }
}

#[test]
fn without_a_port_the_transport_answers_with_one_message_and_changes_nothing() {
    let mut studio = open(Services::headless());
    studio.set_play_start(500.0);
    let answer = Applied {
        message: Some(NOT_ATTACHED.to_owned()),
        ..Applied::default()
    };
    for action in [A::PlayStop, A::StopOrHome] {
        assert_eq!(key(&mut studio, action), answer, "{action:?}");
        assert!(!studio.can(action));
    }
    act(&mut studio, Act::SetPlayStart { tick: 900.0 });
    assert_eq!(studio.editor().play_start(), Tick(900));
    assert_eq!((studio.edits(), studio.audio()), (0, None));
    assert_eq!(studio.take_peaks(), [0.0, 0.0]);
    studio.restart_audio();
    assert!(!studio.wants_frame());
    assert!(studio.take_events().is_empty());
}

#[test]
fn the_transport_is_open_exactly_for_an_open_studio_with_a_port() {
    let (studio, handle) = attached();
    assert!(studio.can(A::PlayStop) && studio.can(A::StopOrHome));
    handle.take();
    let mut empty = Studio::empty(Services::headless());
    empty.attach_playback(Box::new(Recorder(handle.clone())));
    handle.take();
    for action in [A::PlayStop, A::StopOrHome] {
        assert!(!empty.can(action));
        let refused = Applied {
            message: Some("no project is open".to_owned()),
            ..Applied::default()
        };
        assert_eq!(key(&mut empty, action), refused);
    }
    assert!(handle.take().is_empty());
}

#[test]
fn the_keymap_path_and_perform_give_the_same_calls_and_play_starts() {
    let (mut direct, direct_handle) = attached();
    let (through, through_handle) = attached();
    let mut bench = Workbench::from_studio(through);
    let mut ui = Ui::new(TextSystem::bundled());
    let area = Rect::new(0.0, 0.0, 1_440.0, 800.0);
    let keys = [
        (Key::Space, A::PlayStop),
        (Key::Home, A::StopOrHome),
        (Key::Home, A::StopOrHome),
    ];
    let keys = keys
        .into_iter()
        .chain([(Key::P, A::PlayStop), (Key::Home, A::StopOrHome)]);
    for (pressed, action) in keys {
        direct_handle.stop_at(2_400);
        through_handle.stop_at(2_400);
        key(&mut direct, action);
        let events = [press(pressed)];
        ui.begin_frame(1_440, 800, 0.0, &events);
        bench.draw(&mut ui, area, &events);
        let _ = ui.end_frame();
        assert_eq!(through_handle.take(), direct_handle.take(), "{pressed:?}");
        assert_eq!(bench.editor().play_start(), direct.editor().play_start());
    }
    assert_eq!(direct.editor().play_start(), Tick(2_400));
}

#[test]
fn a_workbench_opened_the_headless_way_has_no_audio() {
    let scratch = workbench_common::Scratch::sample("studio-playback-headless");
    let (bench, services) = (
        purloom_app::open_workbench(scratch.path()).unwrap(),
        Services::headless(),
    );
    assert!(bench.studio().audio().is_none() && !bench.studio().can(A::PlayStop));
    assert!(services.playback.is_none());
    assert!(Services::real(std::sync::Arc::new(|| {}))
        .playback
        .is_some());
    let mut snapshot = purloom_app::open_workbench(scratch.path()).unwrap();
    snapshot.load_waveforms(|| {});
    snapshot.wait_waveforms();
    assert!(snapshot.studio().audio().is_none() && !snapshot.studio().can(A::StopOrHome));
    let folder = scratch.path().to_string_lossy().into_owned();
    let args = parse_window_args(&[folder.as_str()]).unwrap();
    let Content::Workbench(content) = open_content(&args).unwrap() else {
        panic!("expected the workbench");
    };
    assert!(content.studio().audio().is_none() && !content.studio().can(A::PlayStop));
}
